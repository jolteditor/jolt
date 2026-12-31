// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/dvcs-impl/src/com/intellij/dvcs/push/ui/VcsPushDialog.java
// - platform/dvcs-impl/src/com/intellij/dvcs/push/ui/PushLog.java
// - platform/dvcs-impl/src/com/intellij/dvcs/push/PushController.java
// - platform/dvcs-impl/src/com/intellij/dvcs/push/ui/SingleRepositoryNode.java
// - platform/dvcs-impl/src/com/intellij/dvcs/push/ui/CommitNode.java
// - platform/dvcs-impl/src/com/intellij/dvcs/push/ui/PushTargetTextField.java
// - platform/dvcs-impl/src/com/intellij/dvcs/push/ui/RepositoryWithBranchPanel.java
// - platform/dvcs-impl/src/com/intellij/dvcs/push/ui/VcsLinkedTextComponent.java
// - platform/dvcs-impl/src/com/intellij/dvcs/push/ui/SimplePushAction.java
// - platform/dvcs-impl/src/com/intellij/dvcs/push/ui/ForcePushAction.kt
// - platform/dvcs-impl/src/com/intellij/dvcs/push/ui/FetchBeforePushAction.kt
// - platform/dvcs-impl/src/com/intellij/dvcs/push/ui/PushDivergenceRules.kt
// - platform/dvcs-api/src/com/intellij/dvcs/push/PushSettings.java
// - plugins/git4idea/backend/src/push/GitPushSupport.java
// - plugins/git4idea/backend/src/push/GitPushTarget.java
// - plugins/git4idea/backend/src/push/GitPushTargetPanel.java
// - plugins/git4idea/backend/src/push/GitPushOptionsPanel.java
// - plugins/git4idea/backend/src/config/GitSharedSettings.java

//! The Push dialog (`VcsPushDialog`) for a project's one Git repository: the push log (`PushLog`),
//! a tree of the current branch's target and the commits a push sends beside the selected
//! commits' changes, the push options in the south panel (`GitPushOptionsPanel`), and Push, an
//! option button whose option is Force Push. Where the target has commits that the source lacks a banner says so, and where
//! they have to be fetched to be known, the button is Fetch.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, InteractiveElement as _, IntoElement, ParentElement, Pixels, Render,
    ScrollHandle, SharedString, Size, StatefulInteractiveElement as _, Styled, Subscription, Window, canvas, div, point, px, size,
};
use jolt_editor::{Editor, EditorEvent, FieldValues, ValuesKind};
use jolt_git::{Commit, Progress, Ref, RefKind, ref_name};
use jolt_ui::action_toolbar::ActionToolbar;
use jolt_ui::balloon::Position;
use jolt_ui::checkbox::CheckBox;
use jolt_ui::colored_text::{ColoredCell, Fragment, FragmentLink, TEXT_BORDER, fragments_width};
use jolt_ui::combo_box::ComboBox;
use jolt_ui::current_theme::tree;
use jolt_ui::dialog::{ConfirmDialog, DialogButton, DialogButtonOption, DialogResult, DialogWrapper};
use jolt_ui::editor_notification_panel::Status;
use jolt_ui::icons::general;
use jolt_ui::inline_banner::InlineBanner;
use jolt_ui::label_balloon::LabelBalloons;
use jolt_ui::list_popup::{ListEntry, ListItem, ListStyle, PopupWindow};
use jolt_ui::popup_menu::ActionTexts;
use jolt_ui::progress_dialog::{ProgressDialog, ProgressWindow};
use jolt_ui::text_icon::TextIcon;
use jolt_ui::tool_window_balloon::MessageType;
use jolt_ui::tree::{CellState, NodeEditor, Tree, TreeEvent, TreeLayout, TreeNode, TreeRow, TreeStyle};
use jolt_ui::{ActionButton, ActiveTheme, FontMetrics};
use jolt_util::machine_path::MachinePathBuf;

use crate::changes_tree::with_view_options;
use crate::commit_changes_browser::CommitChangesBrowser;
use crate::commit_details;
use crate::git::Repository;
use crate::main_menu::{control_text, git_message, message};
use crate::push_divergence::{self, PushDivergence, dvcs_message};
use crate::{push_targets, update_process};
use jolt_protocol::GitInfo;

/// `PushLog`'s preferred size (`setPreferredSize(new JBDimension(800, 450))`).
const LOG_WIDTH: f32 = 800.;
const LOG_HEIGHT: f32 = 450.;
/// `VcsPushDialog.OptionsPanel` under the log: its top border (`emptyTop(2)`), and the border of what is in it at the top and at
/// the left. Git's options go to the south panel, so that only the dialog after a commit has something in it.
const OPTIONS_PANEL_BORDER: f32 = 2.;
const OPTION_BORDER: (f32, f32) = (5., 15.);
/// The log's tree and changes, side by side (`TREE_SPLITTER_PROPORTION`), and its default.
const TREE_SPLITTER: (&str, f32) = ("Vcs.Push.Splitter.Tree.Proportion", 0.5);
/// The changes over the commit's details (`DETAILS_SPLITTER_PROPORTION`).
const DETAILS_SPLITTER: (&str, f32) = ("Vcs.Push.Splitter.Details.Proportion", 0.67);
/// Whether the details show (`PushSettings.SHOW_DETAILS_PANEL`, on by default).
const SHOW_DETAILS_KEY: &str = "Vcs.Push.Settings.SHOW_DETAILS_PANEL";
/// The tree's border (`JBUI.Borders.emptyTop(10)`).
const TREE_TOP: f32 = 10.;
/// A repository row's ipad when it shows no check box (`JBUI.insets(0, 10)`).
const REPOSITORY_IPAD: f32 = 10.;
/// The commits a repository row shows before its "..." row
/// (`PushController.DEFAULT_CHILDREN_PRESENTATION_NUMBER`).
const VISIBLE_COMMITS: usize = 20;
/// The changes' text without a commit.
const NO_COMMITS: &str = "No commits selected";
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
/// What the target's field starts after: an empty renderer (`RepositoryWithBranchPanel.myTextRenderer` with the ipad
/// `insetsLeft(10)`).
const FIELD_START: f32 = REPOSITORY_IPAD + 2. * TEXT_BORDER;
/// The field's border (`EditorTablessBorder`, which `PushTargetTextField` leaves as it is).
const FIELD_BORDER: f32 = 1.;
/// `SetUpstreamCheckbox`'s border: at its left and right.
const UPSTREAM_BORDER: (f32, f32) = (5., 10.);
/// Where a component's balloon points at most (`PopupUtil.showBalloonForComponent`).
const BALLOON_X: f32 = 10.;
/// `myDivergenceBannerHolder`'s border: over the banner, and at its sides.
const BANNER_BORDER: (f32, f32) = (10., 12.);

/// Where a push goes (`GitPushTarget`): a remote's branch, new when the remote doesn't have it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PushTarget {
    pub remote: String,
    /// The branch's name on the remote (`getNameForRemoteOperations`).
    pub branch: String,
    pub new_branch: bool,
    /// The source is to track it from now on, though it tracks another (`shouldSetNewUpstream`).
    pub sets_upstream: bool,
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
            return Some(Self { remote, branch, new_branch: false, sets_upstream: false });
        }
        // `GitUtil.getDefaultOrFirstRemote`.
        let remote = remotes.iter().find(|remote| *remote == "origin").or_else(|| remotes.first())?.clone();
        let exists = |name: &str| Self::commit_of(&remote, name, refs).is_some();
        let branch = source.branch().or(current).map(str::to_owned).unwrap_or_else(|| {
            // `UniqueNameGenerator`.
            let numbered = (2..).map(|number| format!("{DETACHED}{number}"));
            std::iter::once(DETACHED.to_owned()).chain(numbered).find(|name| !exists(name)).expect("one of endless names is free")
        });
        Some(Self::named(&remote, &branch, refs))
    }

    /// `GitPushTarget.parse`: the branch that a remote calls so, or a new one.
    fn named(remote: &str, branch: &str, refs: &[Ref]) -> Self {
        let new_branch = Self::commit_of(remote, branch, refs).is_none();
        Self { remote: remote.to_owned(), branch: branch.to_owned(), new_branch, sets_upstream: false }
    }

    /// What a push without a dialog pushes, and where to.
    pub(crate) fn of_push(repository: &GitInfo) -> Option<(PushSource, Self)> {
        let source = PushSource::current(repository)?;
        let target = Self::default_for(&source, repository.head.branch.as_deref(), &repository.refs, &repository.remote_names())?;
        Some((source, target))
    }

    /// The commit that a remote's branch was at when it was last asked, if it has that branch.
    fn commit_of(remote: &str, branch: &str, refs: &[Ref]) -> Option<String> {
        let is_it = |r: &&Ref| {
            r.kind == RefKind::RemoteBranch && r.name.strip_prefix(remote).is_some_and(|name| name.strip_prefix('/') == Some(branch))
        };
        refs.iter().find(is_it).map(|r| r.target.clone())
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
    fn current(repository: &GitInfo) -> Option<Self> {
        let head = repository.head.clone();
        head.branch.map(Self::Branch).or(head.commit.map(Self::Detached))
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
#[derive(Clone)]
pub(crate) struct PushRequest {
    /// The project's root.
    pub project: MachinePathBuf,
    pub source: PushSource,
    pub target: PushTarget,
    /// `shouldSetUpstream`: a new branch for a source, a branch itself, that tracks none yet, or one that it was said to track.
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

/// A link in a row (`VcsLinkedTextComponent`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowLink {
    /// The target's remote, or "Define remote" where there is none.
    Remote,
    /// The target's branch, which is edited in its place (`VcsEditableTextComponent`).
    Branch,
    /// "...", for more commits.
    More,
    /// "Retry", after a fetch failed.
    Retry,
}

/// What the dialog's button and its options do (`Vcs.Push.Actions`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PushAction {
    Push,
    ForcePush,
    /// Fetches the target's commits, to know them before a push.
    Fetch,
}

/// What the dialog was closed for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PushOutcome {
    Push {
        force: bool,
    },
    /// The commits of these branches are to be shown in the log.
    ShowInLog(Vec<String>),
    UpdateProject,
}

/// Something git does for the dialog, which ends with it.
struct Running(Progress);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// The field that the target's branch is edited in (`PushTargetTextField`).
struct TargetEditor {
    editor: Entity<Editor>,
    /// Whether "Set upstream" is ticked beside it.
    ticked: bool,
    _events: [Subscription; 4],
}

/// A row of the tree: the repository's (its source and target), a commit, or "..." for more.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum PushNode {
    Repository,
    Commit(usize),
    More,
    /// Why the fetch failed (`FetchErrorNode`).
    FetchError,
    /// Why the commits can't be shown (`TextWithLinkNode`).
    LoadError,
}

pub(crate) struct PushDialog {
    repository: Repository,
    root: MachinePathBuf,
    source: Option<PushSource>,
    /// Whether `source` is the current branch.
    current_source: bool,
    /// The branch that is checked out.
    current: Option<String>,
    refs: Vec<Ref>,
    remotes: Vec<String>,
    target: Option<PushTarget>,
    /// The remote and branch proposed as the target, if the remote has it: only then is there a choice to track another
    /// (`SetUpstreamCheckbox.defaultTarget`).
    default_upstream: Option<(String, String)>,
    target_editor: Option<TargetEditor>,
    /// Whether "Set upstream" was ticked as the target was last edited. It counts wherever it shows.
    wants_upstream: bool,
    /// Where the field was drawn last, in the window.
    field_place: Rc<Cell<Bounds<Pixels>>>,
    balloons: LabelBalloons<Self>,
    /// The list of remotes.
    remotes_popup: Option<PopupWindow>,
    /// The outgoing commits, newest first, once loaded.
    commits: Option<Vec<Commit>>,
    /// Which loading of the commits is the last one.
    loading: u64,
    /// What the target has that the source lacks, as far as is known.
    divergence: Option<PushDivergence>,
    /// Whether the remote is asked (`GitIncomingRemoteCheckStrategy`).
    asks_remote: bool,
    remote_check: Option<Running>,
    /// Why the target's commits couldn't be fetched.
    fetch_error: Option<String>,
    /// Why the commits couldn't be read. Until they are there is nothing to push (`RepositoryNode.setChecked(false)`).
    load_error: Option<String>,
    fetching: Option<(ProgressWindow, Running)>,
    outcome: Option<PushOutcome>,
    visible: usize,
    /// The link that the pointer is on.
    hovered_link: Option<RowLink>,
    this: gpui::WeakEntity<Self>,
    tree: Entity<Tree<PushNode>>,
    changes: Entity<CommitChangesBrowser>,
    /// The commits' texts for the tree's speed search (`CommitNode`'s `toString`: the short hash and
    /// the subject in parentheses).
    commit_search_texts: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
    selection: u64,
    push_tags: bool,
    tag_mode: Entity<ComboBox>,
    tag_mode_width: f32,
    /// The settings' protected branches.
    protected: String,
    /// "Preview commits before push", which only the dialog after a commit has.
    previews: Option<bool>,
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
    /// `source` is what is checked out unless given, and `target` where that goes by itself.
    pub fn new(
        repository: Repository,
        info: GitInfo,
        root: MachinePathBuf,
        source: Option<PushSource>,
        target: Option<PushTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let root_name = root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let (current, remotes) = (info.head.branch.clone(), info.remote_names());
        let source = source.or_else(|| PushSource::current(&info));
        let current_source = matches!(&source, Some(PushSource::Branch(branch)) if Some(branch) == current.as_ref());
        let refs = info.refs;
        // Whether the remote has the given one by now is known better here.
        let given = target
            .map(|target| PushTarget { sets_upstream: target.sets_upstream, ..PushTarget::named(&target.remote, &target.branch, &refs) });
        let by_default = || PushTarget::default_for(source.as_ref()?, current.as_deref(), &refs, &remotes);
        let target = given.or_else(by_default);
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
            tree.set_multiple_selection(true);
            tree.leave_enter_to_dialog();
            // `setInvokesStopCellEditing(true)`.
            tree.set_keeps_interrupted(true);
            let edited = view.clone();
            tree.set_editor(move |node, window, cx| match node {
                PushNode::Repository => edited.update(cx, |this, cx| this.edit_target(window, cx)).ok().flatten(),
                _ => None,
            });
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
                PushNode::More | PushNode::FetchError | PushNode::LoadError => {
                    "com.intellij.dvcs.push.ui.VcsLinkedTextComponent".to_owned()
                }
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
        // Its `PushLogChangesBrowser`.
        let (repo, project, dialog_id) = (repository.clone(), root.clone(), cx.entity_id());
        let changes = cx.new(|cx| CommitChangesBrowser::new(repo, project, dialog_id, NO_COMMITS.into(), cx));
        cx.observe(&changes, |_, _, cx| cx.notify()).detach();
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
        let options = cx.try_global::<jolt_settings::GitOptions>().cloned().unwrap_or_default();
        let mut dialog = Self {
            repository,
            root,
            source,
            current_source,
            default_upstream: target
                .as_ref()
                .filter(|target| !target.new_branch)
                .map(|target| (target.remote.clone(), target.branch.clone())),
            target,
            current,
            refs,
            remotes,
            target_editor: None,
            wants_upstream: false,
            field_place: Default::default(),
            balloons: LabelBalloons::new(|this: &mut Self| &mut this.balloons),
            remotes_popup: None,
            commits: None,
            loading: 0,
            divergence: None,
            asks_remote: options.auto_fetch || options.check_remote,
            remote_check: None,
            fetch_error: None,
            load_error: None,
            fetching: None,
            outcome: None,
            visible: VISIBLE_COMMITS,
            hovered_link: None,
            this: cx.weak_entity(),
            tree,
            changes,
            commit_search_texts,
            selection: 0,
            push_tags,
            tag_mode,
            tag_mode_width,
            protected: options.protected_branches,
            previews: None,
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

    pub fn repository(&self) -> &Repository {
        &self.repository
    }

    /// `PushLog.getPreferredFocusedComponent`: the tree.
    pub fn focus(&self, cx: &App) -> gpui::FocusHandle {
        use gpui::Focusable as _;
        self.tree.focus_handle(cx)
    }

    /// The log and the options panel under it, edge to edge in the dialog.
    pub fn preferred_size(&self, cx: &App) -> Size<f32> {
        size(LOG_WIDTH, LOG_HEIGHT + self.options_panel_height(cx))
    }

    fn options_panel_height(&self, cx: &App) -> f32 {
        OPTIONS_PANEL_BORDER + self.previews.map_or(0., |_| OPTION_BORDER.0 + CheckBox::height(1, cx))
    }

    /// The least size: the tree's scroll pane and the divider beside it (the changes have none), over the log's line
    /// and the options panel.
    pub fn minimum_size(&self, window: &Window, cx: &App) -> Size<f32> {
        const LINE: f32 = 1.;
        let (width, height) = jolt_ui::scrollbar::scroll_pane_minimum_size(0., false);
        let option = self.previews.map_or(0., |_| OPTION_BORDER.1 + CheckBox::width(&previews_text(cx), window, cx));
        size((width + LINE).max(option), height + LINE + self.options_panel_height(cx))
    }

    /// `GitPushAfterCommitDialog.createOptionsPanel`: the dialog of "Commit and Push" can say when it wants to be seen, unless the
    /// branch is one of those for which it always is.
    pub fn after_commit(&mut self, previews: bool) {
        self.previews = Some(previews).filter(|_| !self.is_protected());
    }

    /// `GitPushAfterCommitDialog.push`: keeps that choice.
    pub fn keep_previews(&self, cx: &mut App) {
        if self.previews == Some(false) && update_process::git_options(cx).push_dialog {
            update_process::update_git_options(cx, |options| options.push_dialog_protected_only = true);
        }
    }

    /// Its check box, under the log.
    fn render_options_panel(&self, cx: &Context<Self>) -> gpui::Div {
        let this = cx.weak_entity();
        let check_box = self.previews.map(|previews| {
            CheckBox::new("push-previews", previews_text(cx), previews).on_toggle(move |checked, _, cx| {
                let toggled = |this: &mut Self, cx: &mut Context<Self>| {
                    this.previews = Some(checked);
                    cx.notify();
                };
                this.update(cx, toggled).ok();
            })
        });
        let option = check_box.map(|check_box| div().pt(px(OPTION_BORDER.0)).pl(px(OPTION_BORDER.1)).child(check_box));
        div().flex_none().h(px(self.options_panel_height(cx))).pt(px(OPTIONS_PANEL_BORDER)).children(option)
    }

    /// `PushController.isPushAllowed`: a target to push to, in a repository with commits, and not while it is edited.
    pub fn can_push(&self, cx: &App) -> bool {
        self.target.is_some() && self.source.is_some() && self.load_error.is_none() && self.tree.read(cx).editing().is_none()
    }

    pub fn is_protected(&self) -> bool {
        self.target.as_ref().is_some_and(|target| target.is_protected(&self.protected))
    }

    /// `PushDivergenceRules.isFetchRequired`: a push would fail for commits that aren't fetched. Once fetching them has failed the
    /// remote is to decide.
    fn is_fetch_required(&self) -> bool {
        matches!(self.divergence, Some(PushDivergence::FetchRequired { .. })) && self.fetch_error.is_none()
    }

    /// `ComplexPushAction.update`: what the button does, and then its options.
    fn actions(&self) -> &'static [PushAction] {
        match self.is_fetch_required() {
            true => &[PushAction::Fetch, PushAction::Push, PushAction::ForcePush],
            false => &[PushAction::Push, PushAction::ForcePush],
        }
    }

    /// `PushActionBase.isEnabled`. A protected branch can't be pushed to by force.
    fn is_enabled(&self, action: PushAction, cx: &App) -> bool {
        let is_possible = match action {
            PushAction::Push => !self.is_fetch_required(),
            PushAction::ForcePush => !self.is_fetch_required() && !self.is_protected(),
            PushAction::Fetch => self.is_fetch_required(),
        };
        is_possible && self.can_push(cx)
    }

    /// `PushActionBase.getDescription`.
    fn description(&self, action: PushAction, cx: &App) -> Option<SharedString> {
        let text = match action {
            PushAction::Fetch => dvcs_message("action.fetch.before.push.description", &[], cx),
            _ if self.is_fetch_required() => dvcs_message("action.push.fetch.first.description", &[], cx),
            PushAction::Push => return None,
            PushAction::ForcePush => {
                // `CommonBundle.settingsTitle`.
                const PATH: &str = "push.dialog.prohibited.branch.configurable.path";
                let page = message("messages.GitBundle", PATH, &["Settings"], cx);
                let configure = dvcs_message("action.force.push.is.prohibited.settings.link", &[&page], cx);
                match self.target.as_ref().filter(|_| self.is_protected()) {
                    Some(target) => {
                        let is_prohibited = dvcs_message("action.force.push.is.prohibited.description", &[&target.branch], cx);
                        format!("{is_prohibited}<br/>{configure}")
                    }
                    None => configure,
                }
            }
        };
        Some(text.into())
    }

    /// The dialog's button, an option button (`ComplexPushAction`).
    pub fn button(this: &Entity<Self>, cx: &App) -> DialogButton {
        fn label(action: PushAction, cx: &App) -> SharedString {
            let id = match action {
                PushAction::Push => return control_text("messages.DvcsBundle", "action.push", &[], cx),
                PushAction::ForcePush => "Vcs.Push.Force",
                PushAction::Fetch => "Vcs.Push.Fetch",
            };
            ActionTexts::text(id, None, cx).unwrap_or_default()
        }
        /// With its mnemonic, which `label` has for a text of the dialog's own.
        fn main_label(action: PushAction, cx: &App) -> SharedString {
            match action {
                PushAction::Fetch => {
                    let text = ActionTexts::message("messages.ActionsBundle", "action.Vcs.Push.Fetch.text", &[], cx).unwrap_or_default();
                    text.replacen('_', "\u{1B}", 1).into()
                }
                PushAction::Push | PushAction::ForcePush => label(action, cx),
            }
        }
        fn main(this: &Entity<PushDialog>, cx: &App) -> PushAction {
            this.read(cx).actions()[0]
        }
        // In a list, without the mnemonic.
        let plain = |action: PushAction, cx: &App| jolt_ui::mnemonic::without_marker(&label(action, cx));
        let (enabled, labelled, described, options) = (this.clone(), this.clone(), this.clone(), this.clone());
        DialogButton::default(main_label(main(this, cx), cx))
            .enabled_when(move |cx| enabled.read(cx).is_enabled(main(&enabled, cx), cx))
            .label_when(move |cx| main_label(main(&labelled, cx), cx))
            .tooltip_when(move |cx| described.read(cx).description(main(&described, cx), cx))
            .options_when(move |cx| {
                let this = options.read(cx);
                let option = |action: &PushAction| {
                    DialogButtonOption::new(plain(*action, cx), this.is_enabled(*action, cx), this.description(*action, cx))
                };
                this.actions()[1..].iter().map(option).collect()
            })
    }

    /// Does what the dialog's button does, or one of its options: whether the dialog may close for it.
    pub fn perform(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.outcome.is_some() {
            return true;
        }
        let Some(&action) = self.actions().get(index).filter(|action| self.is_enabled(**action, cx)) else { return false };
        match action {
            PushAction::Push => self.outcome = Some(PushOutcome::Push { force: false }),
            PushAction::ForcePush => self.confirm_force_push(window, cx),
            PushAction::Fetch => self.fetch_target(window, cx),
        }
        self.outcome.is_some()
    }

    pub fn take_outcome(&mut self) -> Option<PushOutcome> {
        self.outcome.take()
    }

    /// `ForcePushAction.confirmForcePush`: asks, unless told not to for this target.
    fn confirm_force_push(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        const FORCED: PushOutcome = PushOutcome::Push { force: true };
        let Some(target) = self.target.clone() else { return };
        if push_targets::is_forced_silently(&self.root, &target) {
            self.outcome = Some(FORCED);
            return;
        }
        let commits = self.divergence.as_ref().map_or(0, PushDivergence::remote_commits);
        let question = push_divergence::force_push_question(&target.branch, commits, cx);
        let never_again = dvcs_message("action.force.push.don.t.warn.about.this.target", &[], cx);
        let options = push_divergence::force_push_alert(&question, Some(never_again), cx);
        let (this, handle) = (cx.weak_entity(), window.window_handle());
        let answered = move |chosen: Option<usize>, never_again: bool, cx: &mut App| {
            if chosen != Some(0) {
                return;
            }
            let forced = this.update(cx, |this, _| {
                if never_again {
                    push_targets::force_silently(&this.root, &target);
                }
                this.outcome = Some(FORCED);
            });
            if forced.is_ok() {
                handle.update(cx, |_, window, cx| DialogWrapper::close_window(DialogResult::Button(1), window, cx)).ok();
            }
        };
        jolt_ui::alert_dialog::AlertDialog::show_checked(options, window, answered, cx);
    }

    /// `PushController.fetchRemoteCommits`: fetches the target, then loads the commits again. If that fails the commits stay, with
    /// the reason under them.
    fn fetch_target(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.target.clone().filter(|_| matches!(self.divergence, Some(PushDivergence::FetchRequired { .. }))) else {
            return;
        };
        let progress = Progress::default();
        let cancel = progress.clone();
        let title = dvcs_message("push.divergence.fetch.progress", &[], cx);
        let shown = ProgressWindow::open(title, move |_| cancel.cancel(), window, cx);
        let (told, git) = (shown.dialog().downgrade(), progress.clone());
        cx.spawn(async move |_, cx| {
            // `GitFetchSupportImpl.withIndicator`: GitBundle `git.fetch.progress` over git's last line.
            let tell = |dialog: &mut ProgressDialog, cx: &mut Context<ProgressDialog>| {
                dialog.update("Fetching\u{2026}", git.line(), None, cx);
            };
            while told.update(cx, tell).is_ok() {
                cx.background_executor().timer(jolt_ui::progress_dialog::UPDATES).await;
            }
        })
        .detach();
        self.fetching = Some((shown, Running(progress.clone())));
        cx.notify();
        let (repository, fetched_target) = (self.repository.clone(), target.clone());
        let task = cx.background_spawn(async move {
            let fetched = repository.fetch_branch(&target.remote, &target.branch, &progress).await.unwrap_or(Ok(()));
            (fetched, repository.refs().await)
        });
        cx.spawn(async move |this, cx| {
            let (fetched, refs) = task.await;
            let ended = |this: &mut Self, cx: &mut Context<Self>| {
                if let Some((shown, _)) = this.fetching.take() {
                    shown.close(cx);
                }
                if let Ok(refs) = refs {
                    this.refs = refs;
                }
                match fetched {
                    Ok(()) => this.load_commits(cx),
                    // The one that failed may not be the target any more.
                    Err(_) if this.target.as_ref() != Some(&fetched_target) => {}
                    Err(error) => {
                        this.fetch_error = Some(error.presentable());
                        this.rebuild(cx);
                    }
                }
                cx.notify();
            };
            this.update(cx, ended).ok();
        })
        .detach();
    }

    /// Closes the dialog, to do something else than to push.
    fn leave_for(this: &gpui::WeakEntity<Self>, outcome: PushOutcome, window: &mut Window, cx: &mut App) {
        if this.update(cx, |this, _| this.outcome = Some(outcome)).is_ok() {
            DialogWrapper::close_window(DialogResult::Cancel, window, cx);
        }
    }

    /// `createDivergenceBanner`, in its border: `width` is the dialog's.
    fn render_banner(&self, width: f32, cx: &Context<Self>) -> Option<AnyElement> {
        let divergence = self.divergence.as_ref()?;
        let source = self.source.as_ref().filter(|source| source.is_branch()).and_then(PushSource::branch);
        let can_force_push = !self.is_protected() && matches!(divergence, PushDivergence::Diverged { .. });
        let text = push_divergence::banner_text(divergence, source, can_force_push, self.fetch_error.is_some(), cx);
        let (top, side) = BANNER_BORDER;
        let mut banner = InlineBanner::new("push-divergence", Status::Warning, text, width - 2. * side).without_close_button();
        if let PushDivergence::Diverged { log_branches, .. } = divergence
            && !log_branches.is_empty()
        {
            // `GitVcs`'s display name.
            let show = dvcs_message("push.divergence.banner.show.in.log", &["Git"], cx);
            let (this, branches) = (cx.weak_entity(), log_branches.clone());
            banner = banner.link(show, move |window, cx| Self::leave_for(&this, PushOutcome::ShowInLog(branches.clone()), window, cx));
        }
        let this = cx.weak_entity();
        let update = dvcs_message("push.divergence.banner.update.project", &[], cx);
        let banner = banner.link(update, move |window, cx| Self::leave_for(&this, PushOutcome::UpdateProject, window, cx));
        Some(div().flex_none().pt(px(top)).px(px(side)).child(banner).into_any_element())
    }

    /// The push the dialog sets up, with the tag mode saved for next time (`GitPusher.push`).
    pub fn request(&self, cx: &App) -> Option<PushRequest> {
        let (source, target) = (self.source.clone()?, self.target.clone()?);
        let tag_mode = self.push_tags.then(|| TAG_MODES[self.tag_mode.read(cx).selected()].1.to_owned());
        let saved = tag_mode.clone().map_or(serde_json::Value::Null, serde_json::Value::from);
        jolt_settings::ProjectProperties::set(&self.root, TAG_MODE_KEY, saved);
        // `GitBranchTrackInfo` of the source.
        let tracked = source.branch().and_then(|branch| self.refs.iter().find(|r| r.kind == RefKind::LocalBranch && r.name == branch));
        let tracked = tracked.and_then(|branch| branch.upstream.as_ref()).map(|(_, name)| name.clone());
        Some(PushRequest {
            project: self.root.clone(),
            set_upstream: source.is_branch() && (target.new_branch && tracked.is_none() || target.sets_upstream),
            tracked_target: tracked == Some(target.remote_branch()),
            current_source: self.current_source,
            expected_hash: match &self.divergence {
                Some(divergence) => divergence.remote_tip().to_owned(),
                None => PushTarget::commit_of(&target.remote, &target.branch, &self.refs).unwrap_or_default(),
            },
            source,
            target,
            tag_mode,
        })
    }

    /// `PushController.loadCommitsFromMap`: the outgoing commits, read in the background.
    fn load_commits(&mut self, cx: &mut Context<Self>) {
        // `MyRepoModel.startLoading`.
        (self.divergence, self.fetch_error, self.remote_check, self.load_error) = (None, None, None, None);
        cx.notify();
        let (Some(source), Some(target)) = (self.source.clone(), self.target.clone()) else { return };
        // `PushLog.setBusyLoading`.
        self.tree.update(cx, |tree, cx| tree.set_busy(true, cx));
        self.loading += 1;
        let loading = self.loading;
        let repository = self.repository.clone();
        let task = cx.background_spawn(async move {
            let known = format!("refs/remotes/{}", target.remote_branch());
            let commits = repository.outgoing_commits(&source.revision(), &known, &target.remote, target.new_branch).await?;
            Ok::<_, jolt_git::Error>((commits, push_divergence::detect(&repository, &source, &target, None).await))
        });
        cx.spawn(async move |this, cx| {
            let ((commits, divergence), load_error) = match task.await {
                Ok(loaded) => (loaded, None),
                // `GitOutgoingCommitsProvider.getOutgoingCommits`.
                Err(error) => (Default::default(), Some(error.presentable())),
            };
            this.update(cx, |this, cx| {
                if this.loading != loading {
                    return;
                }
                // `VcsShortCommitDetailsImpl.toString`: `toShortString` (8 characters) and the subject.
                *this.commit_search_texts.borrow_mut() = commits
                    .iter()
                    .map(|commit| format!("{}({})", commit.hash.chars().take(8).collect::<String>(), commit.subject))
                    .collect();
                // The rows of the commits are new ones: with those that were selected the selection goes, back to the repository
                // if it has any (`selectIfNothingSelected`), without the tree scrolling to it.
                if !this.is_repository_selected(cx) {
                    let selected = if commits.is_empty() { Vec::new() } else { vec![PushNode::Repository] };
                    this.tree.update(cx, |tree, cx| tree.select_many(selected, cx));
                }
                this.commits = Some(commits);
                (this.divergence, this.load_error) = (divergence, load_error);
                this.tree.update(cx, |tree, cx| tree.set_busy(false, cx));
                this.rebuild(cx);
                // The selected repository's row now stands for its commits.
                if this.is_repository_selected(cx) {
                    this.selection_changed(cx);
                }
                if this.load_error.is_none() {
                    this.check_remote(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// `PushController.startRemoteCheck`: asks the remote for commits of the target that aren't fetched, once the ones to push
    /// show.
    fn check_remote(&mut self, cx: &mut Context<Self>) {
        let (Some(source), Some(target)) = (self.source.clone(), self.target.clone().filter(|_| self.asks_remote)) else { return };
        let (repository, progress, loading) = (self.repository.clone(), Progress::default(), self.loading);
        self.remote_check = Some(Running(progress.clone()));
        let task = cx.background_spawn(async move { push_divergence::detect(&repository, &source, &target, Some(&progress)).await });
        cx.spawn(async move |this, cx| {
            let divergence = task.await;
            this.update(cx, |this, cx| {
                if this.loading == loading {
                    this.divergence = divergence;
                    cx.notify();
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
            children.extend(self.fetch_error.as_ref().map(|_| TreeNode::leaf(PushNode::FetchError)));
            children.extend(self.load_error.as_ref().map(|_| TreeNode::leaf(PushNode::LoadError)));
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
        self.hovered_link = None;
        self.rebuild(cx);
        // `PushLog.setChildren`.
        if self.is_repository_selected(cx) {
            self.selection_changed(cx);
        }
    }

    /// A link in a row (`VcsLinkedTextComponent.render`), which looks like one while the row is selected or the pointer is over it.
    fn link(&self, link: RowLink, text: impl Into<SharedString>, selected: bool, theme: &jolt_ui::Theme) -> Fragment {
        let is_active = selected || self.hovered_link == Some(link);
        let (clicked, hovered) = (self.this.clone(), self.this.clone());
        let does = FragmentLink::new(move |window, cx| _ = clicked.update(cx, |this, cx| this.follow_link(link, window, cx)))
            .on_hover(move |over, _, cx| _ = hovered.update(cx, |this, cx| this.hover_link(link, over, cx)));
        Fragment::new(text, link_color(is_active, theme)).underline(is_active).link(does)
    }

    fn follow_link(&mut self, link: RowLink, window: &mut Window, cx: &mut Context<Self>) {
        match link {
            RowLink::More => self.show_more(cx),
            RowLink::Retry => self.fetch_target(window, cx),
            RowLink::Remote if self.remotes.is_empty() => self.define_remote(window, cx),
            RowLink::Remote => self.choose_remote(window, cx),
            RowLink::Branch => {
                // The tree asks this for the field.
                let tree = self.tree.clone();
                window.defer(cx, move |window, cx| _ = tree.update(cx, |tree, cx| tree.start_editing(&PushNode::Repository, window, cx)));
            }
        }
    }

    fn hover_link(&mut self, link: RowLink, over: bool, cx: &mut Context<Self>) {
        // Hears of the pointer once more where the field has taken the links' place, and then not when it leaves.
        let over = over && self.tree.read(cx).editing().is_none();
        match over {
            true => self.hovered_link = Some(link),
            false if self.hovered_link == Some(link) => self.hovered_link = None,
            false => {}
        }
        self.tree.update(cx, |_, cx| cx.notify());
    }

    /// `showRemoteSelector`: the remotes and "Define remote", where the link was clicked.
    fn choose_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        const REMOTE: &str = "remote ";
        let item = |remote: &String| ListEntry::Item(ListItem::new(format!("{REMOTE}{remote}"), remote.clone()));
        let define = ListItem::new("define", git_message("push.dialog.target.panel.define.remote", cx));
        let entries = self.remotes.iter().map(item).chain([ListEntry::Separator, ListEntry::Item(define)]).collect();
        let (this, handle) = (cx.weak_entity(), window.window_handle());
        let choose = move |id: SharedString, cx: &mut App| {
            let choose = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| match (id.strip_prefix(REMOTE), &this.target) {
                (Some(remote), Some(target)) => {
                    let target = this.target_named(remote, &target.branch);
                    this.set_target(target, cx);
                }
                _ => this.define_remote(window, cx),
            };
            handle.update(cx, |_, window, cx| this.update(cx, |this, cx| choose(this, window, cx)).ok()).ok();
        };
        let origin = window.bounds().origin + window.mouse_position();
        self.remotes_popup = Some(PopupWindow::open(None, entries, ListStyle::default(), origin, window, choose, cx));
    }

    /// `showDefineRemoteDialog`, then `addRemoteUnderModal`: with the new remote the target is the proposed one again.
    fn define_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let add = move |name: String, url: String, _, window: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| this.add_remote(name, url, window, cx)).ok();
        };
        crate::remotes_dialog::define_remote(&self.repository, self.remotes.clone(), ["origin", ""], window, cx, add);
    }

    fn add_remote(&mut self, name: String, url: String, window: &mut Window, cx: &mut Context<Self>) {
        let repository = self.repository.clone();
        let task = cx.background_spawn(async move {
            repository.define_remote(None, &name, &url).await?;
            Ok::<_, jolt_git::Error>((repository.refs().await?, repository.remotes().await?))
        });
        cx.spawn_in(window, async move |this, cx| {
            let added = task.await;
            let show = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| match added {
                Ok((refs, remotes)) => {
                    (this.refs, this.remotes) = (refs, remotes);
                    let source = this.source.as_ref();
                    let target =
                        source.and_then(|source| PushTarget::default_for(source, this.current.as_deref(), &this.refs, &this.remotes));
                    if let Some(target) = target {
                        this.set_target(target, cx);
                    }
                }
                Err(error) => {
                    let message = |key: &str, args: &[&str]| crate::main_menu::message("messages.GitBundle", key, args, cx);
                    let options = jolt_ui::alert_dialog::AlertOptions {
                        title: message("push.dialog.target.panel.add.remote", &[]).into(),
                        message: message("push.dialog.target.panel.couldnt.add.remote", &[&error.presentable()]).into(),
                        options: vec!["OK".into()],
                        default: 0,
                        icon: jolt_ui::alert_dialog::AlertIcon::Error,
                        do_not_ask: None,
                        help: None,
                    };
                    jolt_ui::alert_dialog::AlertDialog::show(options, window, |_, _| {}, cx);
                }
            };
            this.update_in(cx, show).ok();
        })
        .detach();
    }

    /// `RepositoryNodeListener.onTargetChanged`.
    fn set_target(&mut self, target: PushTarget, cx: &mut Context<Self>) {
        self.tree.update(cx, |_, cx| cx.notify());
        cx.notify();
        if self.target.as_ref() != Some(&target) {
            self.target = Some(target);
            self.load_commits(cx);
        }
    }

    /// The field in place of the row's text (`RepositoryWithBranchPanel.getTreeCellEditorComponent`).
    fn edit_target(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<NodeEditor> {
        let target = self.target.clone()?;
        let source = self.source.as_ref().and_then(PushSource::branch);
        let values = crate::push_targets::suggested(&self.root, &self.repository, source, &target.remote, &self.refs, &self.remotes, cx);
        let editor = jolt_editor::text_field::field_editor(&target.branch, window, cx);
        editor.update(cx, |editor, _| {
            editor.set_completion_values(Some(Rc::new(FieldValues {
                values: Rc::new(move |_| values.clone()),
                typed: |before| before,
                kind: ValuesKind::Several { separators: &[], tip: SharedString::default(), keeps_order: true, always_suggested: true },
            })));
        });
        let focus = gpui::Focusable::focus_handle(editor.read(cx), cx);
        let (selected, unselected) = (editor.clone(), editor.clone());
        let events = [
            cx.observe(&editor, |this, editor, cx| this.clean_up_typed(editor, cx)),
            cx.subscribe(&editor, |this, _, event: &EditorEvent, cx| {
                if let EditorEvent::OpenSettings(page) = event {
                    let name = this.root.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    jolt_settings::open_at(Some((name.into(), this.root.clone())), page, cx);
                }
            }),
            // `PushTargetTextField`'s focus listener.
            cx.on_focus(&focus, window, move |_, _, cx| selected.update(cx, |editor, cx| editor.select_all(cx))),
            cx.on_blur(&focus, window, move |_, _, cx| {
                unselected.update(cx, |editor, cx| editor.move_caret_to(editor.caret(), cx));
            }),
        ];
        // The links are gone from under the pointer.
        self.hovered_link = None;
        self.target_editor = Some(TargetEditor { editor: editor.clone(), ticked: self.wants_upstream, _events: events });
        cx.notify();
        let (drawn, stopped, handle) = (cx.weak_entity(), cx.weak_entity(), window.window_handle());
        let listed = editor.downgrade();
        Some(NodeEditor {
            draw: Rc::new(move |_, window, cx| {
                drawn.update(cx, |this, cx| this.render_target_editor(window, cx)).unwrap_or_else(|_| div().into_any_element())
            }),
            focus,
            wants_escape: Some(Rc::new(move |cx| listed.read_with(cx, |editor, _| editor.completion_state().is_some()).unwrap_or(false))),
            size: size(0., row_height(cx)),
            fills_view: true,
            on_stop: Box::new(move |cx| {
                let keep = |_, window: &mut Window, cx: &mut App| {
                    stopped.update(cx, |this, cx| this.keep_typed(&editor.read(cx).text(), window, cx)).ok();
                };
                handle.update(cx, keep).ok();
            }),
        })
    }

    /// `setupBranchNameInputValidation`: characters that no branch can have are gone at once.
    fn clean_up_typed(&mut self, editor: Entity<Editor>, cx: &mut Context<Self>) {
        let text = editor.read(cx).text();
        let fixed = ref_name::clean_up_on_typing(&text);
        if fixed != text {
            let before: String = text.chars().take(editor.read(cx).caret_offset()).collect();
            let caret = ref_name::clean_up_on_typing(&before).chars().count();
            cx.defer(move |cx| editor.update(cx, |editor, cx| editor.set_text(&fixed, caret, cx)));
        }
        self.tree.update(cx, |_, cx| cx.notify());
    }

    /// `SetUpstreamCheckbox.setVisible`: with a name that a branch can have, other than the proposed one.
    fn offers_upstream(&self, remote: &str, branch: &str) -> bool {
        let is_other = |(default_remote, default_branch): &(String, String)| default_remote != remote || default_branch != branch;
        self.source.as_ref().is_some_and(PushSource::is_branch)
            && self.default_upstream.as_ref().is_some_and(is_other)
            && ref_name::is_valid(branch)
    }

    /// `GitPushTargetPanel.fireOnChange`'s target: the box counts while it shows.
    fn target_named(&self, remote: &str, branch: &str) -> PushTarget {
        let sets_upstream = self.wants_upstream && self.offers_upstream(remote, branch);
        PushTarget { sets_upstream, ..PushTarget::named(remote, branch, &self.refs) }
    }

    /// Enter in the field: it stays while its text can't be a branch (`JTree.stopEditing` with the panel's `InputVerifier`).
    fn finish_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(TargetEditor { editor, .. }) = &self.target_editor else { return };
        let text = editor.read(cx).text();
        match ref_name::is_valid(&text) {
            true => self.tree.update(cx, |tree, cx| tree.stop_editing(cx)),
            false => self.tell_invalid(&text, window, cx),
        }
    }

    /// `editingStopped`: the target is what was typed, if it can be.
    fn keep_typed(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(remote) = self.target.as_ref().map(|target| target.remote.clone()) else { return };
        if !ref_name::is_valid(text) {
            return self.tell_invalid(text, window, cx);
        }
        self.wants_upstream = self.target_editor.as_ref().is_some_and(|field| field.ticked);
        self.set_target(self.target_named(&remote, text), cx);
    }

    /// `PopupUtil.showBalloonForComponent` under the field.
    fn tell_invalid(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let place = self.field_place.get();
        let at = place.origin + point(px(BALLOON_X).min(place.size.width / 2.), place.size.height);
        // `GitPushTarget.parse`.
        let message = format!("Invalid destination branch name: {text}");
        self.balloons.show_message(MessageType::Warning, message, at, Position::Below, Duration::MAX, window, cx);
    }

    /// The field, and "Set upstream" beside it.
    fn render_target_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(TargetEditor { editor, ticked, .. }) = &self.target_editor else { return div().into_any_element() };
        let ticked = *ticked;
        let (editor, text) = (editor.clone(), editor.read(cx).text());
        let offers_upstream = self.target.as_ref().is_some_and(|target| self.offers_upstream(&target.remote, &text));
        let label = git_message("push.dialog.target.panel.upstream.checkbox", cx);
        let this = cx.weak_entity();
        let upstream = offers_upstream.then(|| {
            let (left, right) = UPSTREAM_BORDER;
            let width = left + CheckBox::width(&label, window, cx) + right;
            let toggle = move |on, _: &mut Window, cx: &mut App| {
                let toggle = |this: &mut Self, cx: &mut Context<Self>| {
                    if let Some(field) = &mut this.target_editor {
                        field.ticked = on;
                    }
                    this.tree.update(cx, |_, cx| cx.notify());
                };
                this.update(cx, toggle).ok();
            };
            let check = CheckBox::new("push-set-upstream", label, ticked).unfocusable().on_toggle(toggle);
            let top = ((row_height(cx) - CheckBox::height(1, cx)) / 2.).floor();
            div().relative().flex_none().h_full().w(px(width)).child(div().absolute().left(px(left)).top(px(top)).child(check))
        });
        let theme = cx.theme();
        let (border, background) = (theme.color_or("Borders.color", 0x26282C), theme.color_or("TextField.background", 0x191A1C));
        let place = self.field_place.clone();
        let place = canvas(move |bounds, _, _| place.set(bounds), |_, _, _, _| {}).absolute().inset_0();
        let field = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .border(px(FIELD_BORDER))
            .border_color(border)
            .bg(background)
            .child(place)
            .child(editor);
        div()
            .size_full()
            .flex()
            .pl(px(FIELD_START))
            .on_action(cx.listener(|this, _: &ConfirmDialog, window, cx| this.finish_editing(window, cx)))
            .child(field)
            .children(upstream)
            .into_any_element()
    }

    fn is_repository_selected(&self, cx: &App) -> bool {
        self.tree.read(cx).selection().contains(&&PushNode::Repository)
    }

    /// The one commit that is selected, if it is that alone.
    fn single_commit(&self, cx: &App) -> Option<&Commit> {
        match self.tree.read(cx).selection()[..] {
            [PushNode::Commit(index)] => self.commits.as_ref()?.get(*index),
            _ => None,
        }
    }

    /// `collectSelectedCommitNodes`: the selected commits, or all in the tree with the repository's row, the oldest first
    /// (`getSortedRows`).
    fn selected_commits(&self, cx: &App) -> Vec<Commit> {
        let commits = self.commits.as_deref().unwrap_or_default();
        if self.is_repository_selected(cx) {
            return commits.iter().take(self.visible).rev().cloned().collect();
        }
        let selected = self.tree.read(cx).selection().into_iter().rev();
        let of_row = |node: &PushNode| match node {
            PushNode::Commit(index) => commits.get(*index).cloned(),
            _ => None,
        };
        selected.filter_map(of_row).collect()
    }

    /// `PushLog.onSelectionChanges`: the selected commits' changes, merged, in the browser; the
    /// repository row stands for its commits in the tree.
    fn selection_changed(&mut self, cx: &mut Context<Self>) {
        self.selection += 1;
        let selected = self.selected_commits(cx);
        self.load_details(cx);
        self.changes.update(cx, |changes, cx| match selected.is_empty() {
            true => changes.clear(NO_COMMITS.into(), cx),
            false => changes.show(selected, cx),
        });
    }

    /// `PushLog.updateDetailsPanel`: the details of a single selected commit, else none.
    fn load_details(&mut self, cx: &mut Context<Self>) {
        let generation = self.selection;
        let commit = self.single_commit(cx).cloned();
        self.details = None;
        let Some(commit) = commit else { return };
        let repository = self.repository.clone();
        let hash = commit.hash.clone();
        let task = cx.background_spawn(async move { repository.commit_details(&hash).await });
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
        let (refs, scroll) = (&self.details_refs, &self.details_scroll);
        let pane = commit_details::Pane::Dialog;
        let (panel, _) = commit_details::render_in(details, refs, width, Some(height), false, pane, scroll, &open, window, cx);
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

    /// A row's icon and text, without its node's indent and the label of a new branch (`CustomRenderedTreeNode.render`).
    fn row_cell(&self, node: &PushNode, row_height: f32, selected: bool, cx: &App) -> ColoredCell {
        let theme = cx.theme();
        let foreground = tree::foreground(theme);
        let cell = ColoredCell::new(row_height).ipad(0., 0.);
        match node {
            PushNode::Repository => cell.ipad(REPOSITORY_IPAD, REPOSITORY_IPAD).append_all(self.repository_fragments(selected, cx)),
            PushNode::Commit(index) => {
                let commit = self.commits.as_ref().and_then(|commits| commits.get(*index));
                let text = commit.map(|commit| commit_fragments(&commit.subject, foreground, cx)).unwrap_or_default();
                cell.append_all(text)
            }
            // `PushController.addMoreCommitsNode`: a link to show more.
            PushNode::More => {
                cell.append(Fragment::new(COMMIT_INDENT, foreground)).append(self.link(RowLink::More, "...", selected, theme))
            }
            // `VcsLinkedTextComponent.render` without a link.
            PushNode::LoadError => {
                let error = self.load_error.as_deref().unwrap_or_default().replace('\n', "");
                cell.append(Fragment::new(COMMIT_INDENT, foreground)).append(Fragment::new(error, foreground))
            }
            // `createFetchErrorNode`: the text before the link (`VcsLinkedTextComponent.render`), on one line.
            PushNode::FetchError => {
                // Swing draws nothing for the line breaks (docs/fork-candidates.md).
                let error = self.fetch_error.as_deref().unwrap_or_default().replace('\n', "");
                let text = dvcs_message("push.divergence.fetch.failed", &[&error, ""], cx);
                let retry = dvcs_message("push.divergence.fetch.retry", &[], cx);
                cell.append(Fragment::new(COMMIT_INDENT, foreground))
                    .append(Fragment::new(format!("{text} "), foreground))
                    .append(self.link(RowLink::Retry, retry, selected, theme))
            }
        }
    }

    /// How wide a row is with its indent (`getNodeDimensions`). That a node is at least as wide as the view, for the
    /// target's editor, changes nothing here.
    fn row_width(&self, row: &TreeRow<PushNode>, window: &Window, cx: &App) -> f32 {
        let label = self.target_label(cx).filter(|_| row.id == PushNode::Repository);
        let label = label.map_or(0., |label| ICON_TEXT_GAP + branch_label(label, false, cx).icon_size(window, cx).width);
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
        let fragments = self.repository_fragments(state.selected, cx);
        // `doPaintIcon` with the icon on the right: after the text's end, a whole number (`doPaintText`), and the gap, at the left ipad.
        let text_end = (REPOSITORY_IPAD + TEXT_BORDER + fragments_width(&fragments, window, cx)).floor();
        let label = self.target_label(cx);
        std::rc::Rc::new(move |window, cx| {
            let label = label.clone().map(|label| {
                let icon = branch_label(label, state.selected, cx);
                let height = icon.icon_size(window, cx).height;
                div()
                    .absolute()
                    .left(px(text_end + ICON_TEXT_GAP + REPOSITORY_IPAD))
                    .top(px(((state.row_height - height) / 2.).floor()))
                    .child(icon)
            });
            div().relative().size_full().pl(px(x)).child(cell.clone()).children(label).into_any_element()
        })
    }

    /// `BranchLabels`: what the push does with the target beside sending commits.
    fn target_label(&self, cx: &App) -> Option<SharedString> {
        let target = self.target.as_ref()?;
        let key = match (target.new_branch, target.sets_upstream) {
            (true, true) => "push.dialog.target.panel.new.and.upstream",
            (true, false) => "push.dialog.target.panel.new",
            (false, true) => "push.dialog.target.panel.upstream.label",
            (false, false) => return None,
        };
        Some(git_message(key, cx).into())
    }

    /// `SingleRepositoryNode.render`: the source, the arrow, then the target panel's remote and
    /// branch as links (`GitPushTargetPanel.render`), with "New" at the right for a new branch.
    fn repository_fragments(&self, selected: bool, cx: &App) -> Vec<Fragment> {
        let theme = cx.theme();
        let foreground = tree::foreground(theme);
        let mut fragments = vec![
            Fragment::new(" ", foreground),
            Fragment::new(self.source.as_ref().map(PushSource::presentation).unwrap_or_default(), foreground),
            // `RepositoryWithBranchPanel.getArrow`: `UIUtil.rightArrow` between spaces.
            Fragment::new(" \u{2192} ", foreground),
        ];
        match &self.target {
            Some(target) => {
                fragments.push(self.link(RowLink::Remote, target.remote.clone(), selected, theme));
                fragments.push(Fragment::new(" : ", foreground));
                fragments.push(self.link(RowLink::Branch, target.branch.clone(), selected, theme));
            }
            // `GitPushTargetPanel.updateComponents`: what is wrong, or "Define remote" without remotes.
            None if self.source.is_some() && self.remotes.is_empty() => {
                let text = git_message("push.dialog.target.panel.define.remote", cx);
                fragments.push(self.link(RowLink::Remote, text, selected, theme));
            }
            None => {
                let key =
                    if self.source.is_some() { "push.dialog.target.panel.can.t.push" } else { "push.dialog.target.panel.empty.repository" };
                fragments.push(Fragment::new(git_message(key, cx), theme.color_or("Label.errorForeground", 0xF57E84)));
            }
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
        let change_selected = self.changes.read(cx).has_selection(cx);
        let tree = self.changes.read(cx).tree().clone();
        let has_rows = tree.read(cx).has_rows(cx);
        let single_commit = self.single_commit(cx).is_some();
        let (expand, collapse) = (tree.downgrade(), tree.downgrade());
        let toggle = cx.weak_entity();
        let toolbar = ActionToolbar::new("push-changes-toolbar")
            .button(CommitChangesBrowser::diff_button(&self.changes, cx))
            .separator()
            .button(with_view_options(
                ActionButton::new("push-group-by", "expui/general/show.svg").action("ChangesView.GroupBy", None),
                &tree,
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
                    expand.update(cx, |tree, cx| tree.expand_all(cx)).ok();
                },
            ))
            .button(ActionButton::new("push-collapse", general::COLLAPSE_ALL).action("CollapseAll", None).disabled(!has_rows).on_click(
                move |_, _, cx| {
                    collapse.update(cx, |tree, cx| tree.collapse_all(cx)).ok();
                },
            ));
        let browser = CommitChangesBrowser::render(&self.changes, toolbar, window, cx);
        // The details under the changes while they show for one commit.
        match self.details.as_ref().filter(|_| self.show_details && single_commit) {
            Some(details) => {
                let details = self.render_details(details, window, cx);
                jolt_settings::kept_splitter("push-details-splitter", true, DETAILS_SPLITTER, browser, details).into_any_element()
            }
            None => browser,
        }
    }
}

impl PushDialog {
    fn render_in(&mut self, room: Size<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let banner = self.render_banner(room.width.into(), cx);
        let border = cx.theme().color_or("Borders.color", 0x26282C);
        let changes = self.render_changes(window, cx);
        let balloons = self.balloons.render(&cx.entity(), window, cx);
        let splitter = jolt_settings::kept_splitter("push-log-splitter", false, TREE_SPLITTER, self.tree.clone(), changes);
        // `PushLog`: the splitter over a line at its bottom (`SideBorder.BOTTOM`), then the options panel.
        div()
            .size_full()
            .flex()
            .flex_col()
            .children(banner)
            .child(div().flex_1().min_h_0().border_b_1().border_color(border).child(splitter))
            .child(self.render_options_panel(cx))
            .children(balloons)
    }
}

/// The text of the check box in the dialog after a commit.
fn previews_text(cx: &App) -> SharedString {
    control_text("messages.GitBundle", "push.dialog.preview.commits.before.push", &[], cx)
}

impl Render for PushDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        jolt_ui::size_aware(cx.processor(Self::render_in))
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

/// A mark of `BranchLabels`: `RelativeFont.TINY.small()`, three steps smaller than the tree's font.
fn branch_label(text: SharedString, selected: bool, cx: &App) -> TextIcon {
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
    TextIcon::new(text, size, foreground, background).insets(LABEL_INSETS).round(LABEL_ROUND)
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
    let author = jolt_vcs_log::users::user_name(&commit.author, &commit.author_email);
    let hash = crate::change_diff::short_hash(&commit.hash);
    let message = jolt_editor::with_links(&commit.message);
    let about = text("push.commit.node.tooltip.0.hash.1.date.2.author.3.message", &[&hash, &date, &author, &message]);
    format!("{about}<p style='font-style:italic;color:gray;'>{}</p>", text("push.select.all.commit.details", &[])).into()
}

#[cfg(test)]
mod tests {
    use jolt_util::machine_path::MachinePath;

    use super::*;
    use crate::test_support::{on_worker, wait};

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
        assert!(PushTarget::named("o", "main", &refs).is_protected("master;main"));
        assert!(PushTarget::named("o", "release-1", &refs).is_protected("release-.*"));
    }

    /// A project on `main`, which tracks a remote's branch, with a commit to push and another remote.
    fn with_info(repository: &jolt_git::Repository, cx: &mut gpui::TestAppContext) -> (Repository, GitInfo) {
        let repository = on_worker(repository, cx);
        let info = wait(repository.info(), cx);
        (repository, info)
    }

    fn project() -> (tempfile::TempDir, jolt_git::Repository) {
        use crate::test_support::{commit, git, repository};
        let (folder, repository) = repository(&[("a.txt", "a")]);
        let root = repository.root();
        jolt_settings::ProjectProperties::keep_in_memory(MachinePath::new(root));
        for branch in ["one/main", "one/topic", "two/other"] {
            git(MachinePath::new(root), &["update-ref", &format!("refs/remotes/{branch}"), "HEAD"]);
        }
        git(MachinePath::new(root), &["remote", "add", "one", "nowhere-1"]);
        git(MachinePath::new(root), &["remote", "add", "two", "nowhere-2"]);
        git(MachinePath::new(root), &["branch", "-q", "--set-upstream-to=one/main"]);
        commit(MachinePath::new(root), &[("a.txt", "b")], "second");
        (folder, repository)
    }

    fn type_target(dialog: &Entity<PushDialog>, text: &str, cx: &mut gpui::VisualTestContext) {
        cx.update(|window, cx| dialog.update(cx, |this, cx| this.follow_link(RowLink::Branch, window, cx)));
        cx.run_until_parked_with_frame();
        let editor = dialog.read_with(cx, |this, _| this.target_editor.as_ref().expect("a field").editor.clone());
        assert!(dialog.read_with(cx, |this, cx| this.tree.read(cx).editing().is_some() && !this.can_push(cx)));
        let length = text.chars().count();
        editor.update(cx, |editor, cx| editor.set_text(text, length, cx));
        cx.run_until_parked_with_frame();
    }

    #[gpui::test]
    fn the_target_is_edited_in_its_row(cx: &mut gpui::TestAppContext) {
        let (_folder, repository) = project();
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            jolt_ui::tree::bind_keys(cx);
            crate::test_support::load_texts(cx);
        });
        let root = repository.root().to_owned();
        let (repository, info) = with_info(&repository, cx);
        let (dialog, mut cx) = cx.add_window_view(|window, cx| PushDialog::new(repository, info, root.into(), None, None, window, cx));
        let cx = &mut cx;
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked_with_frame();
        let state = |cx: &gpui::VisualTestContext| {
            dialog.read_with(cx, |this, cx| {
                let target = this.target.clone().expect("a target");
                let label = this.target_label(cx).unwrap_or_default().to_string();
                (target.remote_branch(), label, this.commits.as_ref().map_or(0, Vec::len), this.tree.read(cx).editing().is_some())
            })
        };
        let is = |target: &str, label: &str, commits: usize, editing: bool| (target.to_owned(), label.to_owned(), commits, editing);
        assert_eq!(state(cx), is("one/main", "", 1, false));

        // Its name is selected, however the field was opened.
        let typed = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked_with_frame();
            cx.simulate_input("x");
            let editor = dialog.read_with(cx, |this, _| this.target_editor.as_ref().expect("a field").editor.clone());
            let text = editor.read_with(cx, |editor, _| editor.text());
            cx.simulate_keystrokes("escape escape");
            cx.run_until_parked_with_frame();
            (text, state(cx).3)
        };
        cx.update(|window, cx| dialog.update(cx, |this, cx| this.follow_link(RowLink::Branch, window, cx)));
        assert_eq!(typed(cx), ("x".into(), false));
        cx.simulate_keystrokes("f2");
        assert_eq!(typed(cx), ("x".into(), false));

        // What no branch can have is gone at once, and Enter keeps the rest.
        type_target(&dialog, "new na~me", cx);
        cx.dispatch_action(ConfirmDialog);
        cx.run_until_parked_with_frame();
        assert_eq!(state(cx), is("one/new-name", "New", 1, false));
        let request = |cx: &gpui::VisualTestContext| dialog.read_with(cx, |this, cx| this.request(cx).expect("a request"));
        assert!(!request(cx).set_upstream && !request(cx).tracked_target && request(cx).expected_hash.is_empty());

        // A name that can't be one keeps the field open; Escape leaves the target as it was.
        type_target(&dialog, "a.", cx);
        cx.dispatch_action(ConfirmDialog);
        cx.run_until_parked_with_frame();
        assert_eq!(state(cx), is("one/new-name", "New", 1, true));
        cx.simulate_keystrokes("escape");
        cx.run_until_parked_with_frame();
        assert_eq!(state(cx), is("one/new-name", "New", 1, false));

        // To another branch that is there, which is to be tracked. Something else in the tree ends the editing, too.
        type_target(&dialog, "topic", cx);
        dialog.update(cx, |this, _| {
            assert!(this.offers_upstream("one", "topic") && !this.offers_upstream("one", "main") && !this.offers_upstream("one", "a."));
            this.target_editor.as_mut().expect("the field").ticked = true;
        });
        dialog.update(cx, |this, cx| this.tree.update(cx, |tree, cx| tree.select(Some(PushNode::Commit(0)), cx)));
        cx.run_until_parked_with_frame();
        assert_eq!(state(cx), is("one/topic", "Upstream", 1, false));
        assert!(request(cx).set_upstream && !request(cx).tracked_target && !request(cx).expected_hash.is_empty());
        // The commits were read anew, and their row isn't the one that was selected.
        assert!(dialog.read_with(cx, |this, cx| this.is_repository_selected(cx)));
        // So it is for another remote's, but not for the branch that is tracked already.
        dialog.update(cx, |this, cx| this.set_target(this.target_named("two", "topic"), cx));
        cx.run_until_parked_with_frame();
        assert_eq!(state(cx), is("two/topic", "New & Upstream", 1, false));
        dialog.update(cx, |this, cx| this.set_target(this.target_named("one", "topic"), cx));
        type_target(&dialog, "main", cx);
        cx.dispatch_action(ConfirmDialog);
        cx.run_until_parked_with_frame();
        assert_eq!(state(cx), is("one/main", "", 1, false));
        assert!(!request(cx).set_upstream && request(cx).tracked_target);
    }

    #[gpui::test]
    fn commits_that_the_target_has_are_told_of(cx: &mut gpui::TestAppContext) {
        use crate::test_support::{diverged_project, git};
        let (_folder, _others, repository) = diverged_project();
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            crate::test_support::load_texts(cx);
        });
        let root = repository.root().to_owned();
        let at = on_worker(&repository, cx);
        let hash = |revision: &str| git(MachinePath::new(&root), &["rev-parse", revision]);
        let known = hash("origin/work");

        // What is known without asking.
        let source = PushSource::Branch("main".into());
        let target = PushTarget::named("origin", "work", &repository.refs().unwrap());
        let one = PushDivergence::Diverged {
            remote_commits: 1,
            remote_tip: known.clone(),
            log_branches: vec!["main".into(), "origin/work".into()],
        };
        assert_eq!(wait(push_divergence::detect(&at, &source, &target, None), cx), Some(one));
        // Nothing to push, or nothing there that the source lacks.
        let first = PushSource::Detached(hash("main~1"));
        assert_eq!(wait(push_divergence::detect(&at, &first, &target, None), cx), None);
        let new = PushTarget::named("origin", "new", &repository.refs().unwrap());
        assert_eq!(wait(push_divergence::detect(&at, &source, &new, None), cx), None);

        let (dialog, mut cx) = {
            let ((repository, info), root) = (with_info(&repository, cx), root.clone());
            cx.add_window_view(|window, cx| PushDialog::new(repository, info, root.into(), None, None, window, cx))
        };
        let cx = &mut cx;
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked_with_frame();
        let enabled = |cx: &gpui::VisualTestContext| {
            dialog.read_with(cx, |this, cx| {
                let actions = this.actions().iter();
                actions.map(|action| (*action, this.is_enabled(*action, cx))).collect::<Vec<_>>()
            })
        };
        let banner = |cx: &gpui::VisualTestContext| {
            dialog.read_with(cx, |this, cx| {
                let divergence = this.divergence.as_ref()?;
                Some(push_divergence::banner_text(divergence, Some("a<b"), true, this.fetch_error.is_some(), cx))
            })
        };
        let perform = |index: usize, cx: &mut gpui::VisualTestContext| {
            let done = cx.update(|window, cx| dialog.update(cx, |this, cx| this.perform(index, window, cx)));
            cx.run_until_parked_with_frame();
            done
        };
        // What the banner says in the other cases.
        cx.update(|_, cx| {
            let diverged = |count| PushDivergence::Diverged { remote_commits: count, remote_tip: known.clone(), log_branches: Vec::new() };
            let text = |divergence, branch, can_force| push_divergence::banner_text(&divergence, branch, can_force, false, cx);
            assert_eq!(
                text(diverged(1), Some("main"), false),
                "Push will be rejected, branch 'main' has diverged from the remote: 1 remote commit is not in your local branch. The \
                 target branch is protected, so update the project first."
            );
            assert_eq!(
                text(diverged(3), None, true),
                "Push will be rejected, the remote branch has diverged: 3 remote commits are not in the pushed commits. To keep them, \
                 update the project first. To replace them, use Force Push."
            );
        });
        // The remote has told of the other one.
        let required = Some(PushDivergence::FetchRequired { remote_tip: known });
        assert_eq!(dialog.read_with(cx, |this, _| this.divergence.clone()), required);
        let fetch_first = [(PushAction::Fetch, true), (PushAction::Push, false), (PushAction::ForcePush, false)];
        assert_eq!(enabled(cx), fetch_first);
        assert_eq!(
            banner(cx).as_deref(),
            Some(
                "Push will be rejected, branch 'a&lt;b' has diverged from the remote, and there are unfetched remote commits. Fetch \
                 them to review them before a force push."
            )
        );
        assert!(!perform(1, cx));
        assert!(!perform(0, cx), "it stays for that");
        let two = PushDivergence::Diverged {
            remote_commits: 2,
            remote_tip: hash("origin/work"),
            log_branches: vec!["main".into(), "origin/work".into()],
        };
        assert_eq!(dialog.read_with(cx, |this, _| this.divergence.clone()), Some(two));
        let known = [(PushAction::Push, true), (PushAction::ForcePush, true)];
        assert_eq!(enabled(cx), known);
        assert!(banner(cx).is_some_and(|text| text.contains("2 remote commits")));
        assert_eq!(dialog.read_with(cx, |this, cx| this.request(cx).expect("a request").expected_hash), hash("origin/work"));

        // A force push is asked about.
        assert!(!perform(1, cx));
        let question = *cx.windows().last().expect("the question");
        let mut question = gpui::VisualTestContext::from_window(question, cx);
        question.dispatch_action(jolt_ui::dialog::ConfirmDialog);
        assert_eq!(dialog.update(cx, |this, _| this.take_outcome()), Some(PushOutcome::Push { force: true }));
        push_targets::force_silently(MachinePath::new(&root), &target);
        assert!(perform(1, cx));
        assert_eq!(dialog.update(cx, |this, _| this.take_outcome()), Some(PushOutcome::Push { force: true }));

        // Where fetching fails the remote is to decide.
        git(MachinePath::new(&root), &["remote", "set-url", "origin", "nowhere"]);
        dialog.update(cx, |this, _| this.divergence.clone_from(&required));
        assert_eq!(enabled(cx), fetch_first);
        assert!(!perform(0, cx));
        assert_eq!(enabled(cx), known);
        assert!(banner(cx).is_some_and(|text| text.starts_with("Push may be rejected")));
        let (error, commits) = dialog.read_with(cx, |this, cx| {
            let text = this.row_cell(&PushNode::FetchError, 0., false, cx).main_text(usize::MAX);
            (text, this.commits.as_ref().map(Vec::len))
        });
        assert!(error.starts_with("   Fetch failed: 'nowhere'") && error.ends_with("  Retry"), "{error}");
        assert_eq!(commits, Some(1));
        // Until the target is another.
        dialog.update(cx, |this, cx| this.set_target(new, cx));
        cx.run_until_parked_with_frame();
        assert_eq!((banner(cx), dialog.read_with(cx, |this, _| this.fetch_error.clone())), (None, None));
        // Commits that can't be read aren't none: the reason shows, and nothing can be pushed until they are.
        let read = |source: &str, cx: &mut gpui::VisualTestContext| {
            dialog.update(cx, |this, cx| {
                this.source = Some(PushSource::Branch(source.into()));
                this.load_commits(cx);
            });
            cx.run_until_parked_with_frame();
            dialog.read_with(cx, |this, cx| {
                let error = this.load_error.is_some().then(|| this.row_cell(&PushNode::LoadError, 0., false, cx).main_text(usize::MAX));
                (this.can_push(cx), error)
            })
        };
        let (can_push, error) = read("gone", cx);
        assert!(!can_push && error.as_ref().is_some_and(|error| error.contains("gone") && !error.contains("fatal:")), "{error:?}");
        assert_eq!(read("main", cx), (true, None));
    }

    #[gpui::test]
    fn recent_targets_are_suggested_first(cx: &mut gpui::TestAppContext) {
        let (_folder, repository) = project();
        cx.update(crate::test_support::load_texts);
        let at = on_worker(&repository, cx);
        let (root, refs, remotes) = (repository.root().to_owned(), repository.refs().unwrap(), repository.remotes().unwrap());
        let push = |branch: &str, remote: &str| {
            let request = PushRequest {
                project: root.clone().into(),
                source: PushSource::Branch("main".into()),
                target: PushTarget::named(remote, branch, &refs),
                set_upstream: false,
                tag_mode: None,
                expected_hash: String::new(),
                tracked_target: false,
                current_source: true,
            };
            wait(crate::push_targets::remember(MachinePath::new(&root), &at, &request), cx);
        };
        push("other", "one");
        push("review", "one");
        push("far", "two");
        // The proposed one isn't kept.
        push("main", "one");
        let suggested = |source: &str, remote: &str| {
            let values =
                cx.update(|cx| crate::push_targets::suggested(MachinePath::new(&root), &at, Some(source), remote, &refs, &remotes, cx));
            let shown = |value: jolt_editor::FieldValue| format!("{}{}", value.text, if value.icon.is_some() { "*" } else { "" });
            values.into_iter().map(shown).collect::<Vec<_>>().join(" ")
        };
        assert_eq!(suggested("main", "one"), "review* other* main topic");
        assert_eq!(suggested("main", "two"), "far* main topic other");
        assert_eq!(suggested("topic", "one"), "main topic other");
    }
}
