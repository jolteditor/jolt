// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/shared/src/com/intellij/vcs/git/branch/popup/GitBranchesPopupBase.kt
// - plugins/git4idea/shared/src/com/intellij/vcs/git/branch/popup/GitDefaultBranchesPopup.kt
// - plugins/git4idea/shared/src/com/intellij/vcs/git/branch/popup/GitDefaultBranchesPopupStep.kt
// - plugins/git4idea/shared/src/com/intellij/vcs/git/branch/popup/GitDefaultBranchesTreeRenderer.kt
// - plugins/git4idea/shared/src/com/intellij/vcs/git/branch/tree/GitBranchesTreeRenderer.kt
// - plugins/git4idea/shared/src/com/intellij/vcs/git/branch/tree/GitBranchesTreeModel.kt
// - plugins/git4idea/shared/src/com/intellij/vcs/git/branch/tree/GitBranchesTreeModelUtil.kt
// - plugins/git4idea/shared/src/com/intellij/vcs/git/branch/tree/GitBranchesTreeSingleRepoModel.kt
// - plugins/git4idea/shared/src/com/intellij/vcs/git/ui/GitBranchesTreeIconProvider.kt
// - plugins/git4idea/shared/src/com/intellij/vcs/git/ui/GitIncomingOutgoingUi.kt
// - plugins/git4idea/shared/src/com/intellij/vcs/git/ui/GitBranchPresentation.java (truncateBranchName)
// - plugins/git4idea/backend/src/ui/branch/GitBranchPopupActions.java (the quoted branch names)
// - plugins/git4idea/backend/src/ui/branch/GitBranchManager.kt (the predefined favorites)
// - plugins/git4idea/backend/src/branch/GitBranchesCollection.java (MAX_RECENT_CHECKOUT_BRANCHES)
// - plugins/git4idea/backend/src/actions/ref/GitSingleRefAction.kt and the actions of the Git.Branch group

//! The Branches popup (`GitDefaultBranchesPopup`, New UI): a window of its own with a search field
//! and a toolbar over a tree of the popup's actions, then the recent, local and remote branches
//! and the tags, grouped by directory. Typing filters the tree; choosing a branch opens its
//! actions (`Git.Branch`) in a popup to the right, as a `WizardPopup` opens its next step.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, FocusHandle, Focusable, Hsla, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Render, SharedString, Styled as _, Task, WeakEntity, Window, WindowHandle,
    div, point, px, size,
};
use jolt_git::{RefKind, Repository};
use jolt_ui::action_toolbar::ActionToolbar;
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::list_popup::{ListEntry, ListItem, ListPopup, ListPopupEvent, ListStyle};
use jolt_ui::popup_menu::{ActionGroups, MenuEntry, MenuIcon, MenuItem, present};
use jolt_ui::search_field::{self, SearchFieldWithExtension};
use jolt_ui::text_field::{TextField, TextFieldEvent};
use jolt_ui::text_metrics::java_string_width;
use jolt_ui::tree::{CellState, Tree, TreeEvent, TreeLayout, TreeNode, TreeRow};
use jolt_ui::window_mouse::{WindowMouse, resize_zones};
use jolt_ui::{ActionButton, ActiveTheme, FontMetrics, icon};

use crate::branch_actions::{self, BranchAction};
use crate::compared_changes::{Compared, Comparison};
use crate::project_sidebar::worktrees::{self, Folder};
use crate::workbench::Workbench;

/// A branch's actions (`GitSingleRefActions.getSingleRefActionGroup`).
const BRANCH_ACTIONS: &str = "Git.Branch";

/// `GitBranchesPopupBase`'s New UI minimum size: 375 by 300, and the drag area above the search
/// (`NEW_UI_MIN_HEIGHT_DELTA`).
const MIN_WIDTH: f32 = 375.;
const DRAG_AREA_HEIGHT: f32 = 8.;
const DRAG_AREA_BORDER: f32 = 2.;
const MIN_HEIGHT: f32 = 300. + DRAG_AREA_HEIGHT + 2. * DRAG_AREA_BORDER;
/// The search row's border (`empty(0, 10, 0, 8)`) and the toolbar's (`emptyLeft(6)`).
const SEARCH_LEFT: f32 = 10.;
const SEARCH_RIGHT: f32 = 8.;
const TOOLBAR_LEFT: f32 = 6.;
/// The tree's border: 5 on top without a title, 22 at the left (`configureTreePresentation`).
const TREE_TOP: f32 = 5.;
const TREE_LEFT: f32 = 22.;
/// `visibleRowCount`'s cap.
const MAX_VISIBLE_ROWS: usize = 20;
/// The renderer's right border (`ActionsList.cellPadding().right`).
const CELL_RIGHT: f32 = 12.;
/// The main icon's right border, the arrow's left one, and the secondary text's left one; with no
/// arrow, the secondary text keeps `Popup.Selection.innerInsets().right` at its right.
const MAIN_ICON_GAP: f32 = 4.;
const ARROW_GAP: f32 = 4.;
const SECONDARY_GAP: f32 = 10.;
const SELECTION_INNER_RIGHT: f32 = 8.;
/// `GitIncomingOutgoingUi`: the counters' icon-text gap, and their borders (`empty(1, 10, 0, 1)`
/// incoming, `empty(1, 2, 0, 10)` outgoing).
const COUNTER_ICON_GAP: f32 = 1.;
const COUNTER_ICON: f32 = 12.;
/// The icons' size, and `SimpleColoredComponent.getMinHeight`.
const ICON_SIZE: i32 = 16;
const MIN_TEXT_HEIGHT: i32 = 16;
/// `GitBranchesCollection.MAX_RECENT_CHECKOUT_BRANCHES`.
const MAX_RECENT_CHECKOUT_BRANCHES: usize = 5;
/// `GitBranchesTreeUtil.FILTER_DEBOUNCE_MS`.
const FILTER_DEBOUNCE: Duration = Duration::from_millis(100);
/// `GitBranchPopupActions.MAX_BRANCH_NAME_LENGTH`, and `GitBranchPresentation`'s suffix kept and
/// the length it lets pass.
const MAX_BRANCH_NAME_LENGTH: usize = 40;
const BRANCH_NAME_SUFFIX_LENGTH: usize = 5;
const BRANCH_NAME_LENGTH_DELTA: usize = 4;
/// `DvcsIncomingOutgoingColors` (dark).
const INCOMING_FOREGROUND: u32 = 0x548AF7;
const OUTGOING_FOREGROUND: u32 = 0x57965C;
/// The groups of refs (`GitRefType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum RefType {
    Recent,
    Local,
    Remote,
    Tags,
}

impl RefType {
    /// `GitRefType.getText`.
    fn text(self) -> &'static str {
        match self {
            Self::Recent => "Recent",
            Self::Local => "Local",
            Self::Remote => "Remote",
            Self::Tags => "Tags",
        }
    }

    fn kind(self) -> RefKind {
        match self {
            Self::Recent | Self::Local => RefKind::LocalBranch,
            Self::Remote => RefKind::RemoteBranch,
            Self::Tags => RefKind::Tag,
        }
    }
}

/// A node of the tree.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Node {
    /// One of the popup's actions, by its id.
    Action(SharedString),
    Separator(usize),
    Group(RefType),
    /// Refs sharing a prefix (`BranchesPrefixGroup`): its parts.
    Folder(RefType, Vec<String>),
    /// A ref by its name (`origin/main` for a remote branch).
    Ref(RefType, String),
    /// Jolt's own group of the repository's folders, when it has worktrees.
    Worktrees,
    /// The one in this folder.
    Worktree(PathBuf),
    /// Shows the rest of them.
    MoreWorktrees,
}

/// How many worktrees show at first, beside the repository's own folder.
const SHOWN_WORKTREES: usize = 5;

/// A row of the popup's actions (`PopupFactoryImpl.ActionItem`).
#[derive(Clone, Debug)]
struct ActionRow {
    id: SharedString,
    text: SharedString,
    icon: Option<SharedString>,
    shortcut: Option<SharedString>,
    enabled: bool,
}

/// The repository's refs as the popup shows them (`GitRepositoryModel.state`).
#[derive(Clone, Debug, Default)]
pub(crate) struct RefsState {
    pub current: Option<String>,
    /// HEAD's short hash, which stands for the current branch while detached.
    pub head: Option<String>,
    pub locals: Vec<String>,
    pub upstreams: HashMap<String, String>,
    pub remotes: Vec<String>,
    pub tags: Vec<String>,
    /// `collectRecentCheckoutBranches`, newest first.
    pub recent: Vec<String>,
    pub in_out: HashMap<String, (usize, usize)>,
    pub has_remotes: bool,
    /// The branches that another worktree has checked out, with its folder.
    pub elsewhere: HashMap<String, PathBuf>,
}

impl RefsState {
    pub fn read(repository: &Repository) -> Self {
        let mut state = Self::default();
        let others = repository.worktrees().into_iter().filter(|worktree| worktree.path != repository.root());
        state.elsewhere = others.filter_map(|worktree| Some((worktree.branch?, worktree.path))).collect();
        let remote_names = repository.remotes().unwrap_or_default();
        for r in repository.refs().unwrap_or_default() {
            match r.kind {
                RefKind::LocalBranch => {
                    if let Some((_, upstream)) = &r.upstream {
                        state.upstreams.insert(r.name.clone(), upstream.clone());
                    }
                    state.locals.push(r.name);
                }
                RefKind::RemoteBranch if !remote_names.contains(&r.name) => state.remotes.push(r.name),
                RefKind::RemoteBranch => {}
                RefKind::Tag => state.tags.push(r.name),
            }
        }
        state.current = repository.current_branch();
        // `DvcsUtil.getShortHash`.
        state.head = repository.head().map(|hash| hash.chars().take(8).collect());
        let locals = state.locals.clone();
        // `GitBranchesCollection` keeps the first few.
        state.recent = repository.recent_checkouts(|name| locals.iter().any(|local| local == name));
        state.recent.truncate(MAX_RECENT_CHECKOUT_BRANCHES);
        state.in_out = repository.in_out_counts();
        state.has_remotes = !remote_names.is_empty();
        state
    }

    pub(crate) fn is_current(&self, kind: RefKind, name: &str) -> bool {
        kind == RefKind::LocalBranch && self.current.as_deref() == Some(name)
    }
}

/// The refs the user marked or unmarked as favorites (`DvcsBranchSettings`), kept for the session.
#[derive(Default)]
struct Favorites {
    added: HashSet<(RefKind, String)>,
    excluded: HashSet<(RefKind, String)>,
}

impl gpui::Global for Favorites {}

/// `GitBranchManager.isFavorite`: marked by the user, or one of the default branches
/// (`getDefaultBranchNames`) the user didn't unmark.
pub(crate) fn is_favorite(kind: RefKind, name: &str, cx: &App) -> bool {
    let key = (kind, name.to_owned());
    let favorites = cx.try_global::<Favorites>();
    if favorites.is_some_and(|favorites| favorites.excluded.contains(&key)) {
        return false;
    }
    let predefined = match kind {
        RefKind::LocalBranch => name == "master" || name == "main",
        RefKind::RemoteBranch => name == "origin/master" || name == "origin/main",
        RefKind::Tag => false,
    };
    predefined || favorites.is_some_and(|favorites| favorites.added.contains(&key))
}

pub(crate) fn toggle_favorite(kind: RefKind, name: &str, cx: &mut App) {
    let favorite = is_favorite(kind, name, cx);
    let favorites = cx.default_global::<Favorites>();
    let key = (kind, name.to_owned());
    if favorite {
        favorites.added.remove(&key);
        favorites.excluded.insert(key);
    } else {
        favorites.excluded.remove(&key);
        favorites.added.insert(key);
    }
}

/// `GitBranchPresentation.truncateBranchName` with the popup's length (no issue ids to keep).
pub(crate) fn truncate_branch_name(name: &str) -> String {
    let length = name.encode_utf16().count();
    let max = MAX_BRANCH_NAME_LENGTH - 1;
    if length <= MAX_BRANCH_NAME_LENGTH + BRANCH_NAME_LENGTH_DELTA || max < BRANCH_NAME_SUFFIX_LENGTH + 1 {
        return name.to_owned();
    }
    jolt_ui::strings::shorten_text_with_ellipsis(name, max, BRANCH_NAME_SUFFIX_LENGTH)
}

/// `getSelectedBranchTruncatedPresentation`: the name truncated, in quotes.
pub(crate) fn quoted(name: &str) -> String {
    format!("'{}'", truncate_branch_name(name))
}

/// The popup's settings (`GitVcsSettings`): its header menu's toggles, kept with the project.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PopupSettings {
    /// "Show Actions in Search Results" (`GitBranchesTreeFilters.byActions`).
    filter_actions: bool,
    /// "Group by Directory" (`DvcsBranchSettings`' `GROUPING_BY_DIRECTORY`).
    grouping: bool,
    show_recent: bool,
    show_tags: bool,
}

const SETTINGS_KEY: &str = "Git.Branches.Popup.Settings";

impl PopupSettings {
    /// All on, as `GitVcsSettings` starts.
    fn load(root: &std::path::Path) -> Self {
        let saved = jolt_settings::ProjectProperties::get(root, SETTINGS_KEY);
        let flag = |key: &str| saved.as_ref().and_then(|value| value.get(key)).and_then(|value| value.as_bool()).unwrap_or(true);
        Self {
            filter_actions: flag("filterActions"),
            grouping: flag("grouping"),
            show_recent: flag("showRecent"),
            show_tags: flag("showTags"),
        }
    }

    fn save(self, root: &std::path::Path) {
        let value = serde_json::json!({
            "filterActions": self.filter_actions,
            "grouping": self.grouping,
            "showRecent": self.show_recent,
            "showTags": self.show_tags,
        });
        jolt_settings::ProjectProperties::set(root, SETTINGS_KEY, value);
    }
}

/// The groups that were open as the popup closed, and the folders right in them, by their texts (`GitBranchesPopupTreeStateHolder`).
const TREE_STATE_KEY: &str = "GitBranchesPopupTreeState";

/// How a group or a folder right in one is kept.
fn kept_path(node: &Node) -> Option<Vec<&str>> {
    match node {
        Node::Group(ty) => Some(vec![ty.text()]),
        Node::Folder(ty, parts) if parts.len() == 1 => Some(vec![ty.text(), &parts[0]]),
        _ => None,
    }
}

/// The header's Settings menu (`Git.Branches.Popup.Settings`), its toggles for one repository.
fn settings_entries(settings: PopupSettings) -> Vec<ListEntry> {
    let toggle = |id: &str, text: &str, on: bool| {
        let item = ListItem::new(id.to_owned(), text.to_owned());
        ListEntry::Item(item.toggle(on))
    };
    vec![
        toggle("git.branches.popup.filter.by.action", "Show Actions in Search Results", settings.filter_actions),
        ListEntry::Separator,
        toggle("git.branches.group.by.directory", "Group by Directory", settings.grouping),
        toggle("git.branches.show.recent", "Show Recent Branches", settings.show_recent),
        toggle("git.branches.show.tags", "Show Tags", settings.show_tags),
        // `GitBranchesTreePopupResizeAction`: once the popup was resized, which isn't kept yet.
        ListEntry::Item(ListItem::new("git.branches.popup.resize", "Restore Popup Size").enabled(false).unported()),
    ]
}

/// What the tree shows for a filter: its roots, the node to select, and the paths to expand.
struct Built {
    roots: Vec<TreeNode<Node>>,
    preferred: Option<Node>,
    expand: Vec<Node>,
}

/// The tree's model (`GitBranchesTreeSingleRepoModel`).
struct Model {
    actions: Vec<Option<ActionRow>>,
    refs: RefsState,
    /// The folder of the project that the popup is for.
    here: PathBuf,
    folders: Vec<Folder>,
    /// Whether all of them show.
    shows_all_folders: bool,
    /// "Show Actions in Search Results", "Group by Directory", "Show Recent Branches", "Show
    /// Tags" (`GitVcsSettings`).
    filter_actions: bool,
    grouping: bool,
    show_recent: bool,
    show_tags: bool,
}

impl Model {
    fn apply(&mut self, settings: PopupSettings) {
        self.filter_actions = settings.filter_actions;
        self.grouping = settings.grouping;
        self.show_recent = settings.show_recent;
        self.show_tags = settings.show_tags;
    }

    fn settings(&self) -> PopupSettings {
        PopupSettings {
            filter_actions: self.filter_actions,
            grouping: self.grouping,
            show_recent: self.show_recent,
            show_tags: self.show_tags,
        }
    }
}

/// A group's refs as a tree of folders (`LazyRefsSubtreeHolder.buildSubTree`), in the order the
/// refs come.
enum Subtree {
    Ref(String),
    Folder(Vec<(String, Subtree)>),
}

fn build_subtree(level: Vec<(Vec<String>, String)>) -> Vec<(String, Subtree)> {
    let mut result: Vec<(String, Option<Subtree>)> = Vec::new();
    let mut groups: Vec<(String, Vec<(Vec<String>, String)>)> = Vec::new();
    for (parts, name) in level {
        let (first, rest) = parts.split_first().map(|(first, rest)| (first.clone(), rest.to_vec())).unwrap_or_default();
        if rest.is_empty() {
            match result.iter_mut().find(|(key, _)| *key == first) {
                Some(entry) => entry.1 = Some(Subtree::Ref(name)),
                None => result.push((first, Some(Subtree::Ref(name)))),
            }
        } else {
            match groups.iter_mut().find(|(key, _)| *key == first) {
                Some(group) => group.1.push((rest, name)),
                None => {
                    // Keeps the folder's place among the refs (`LinkedHashMap`).
                    if !result.iter().any(|(key, _)| *key == first) {
                        result.push((first.clone(), None));
                    }
                    groups.push((first, vec![(rest, name)]));
                }
            }
        }
    }
    for (prefix, children) in groups {
        let folder = Subtree::Folder(build_subtree(children));
        if let Some(entry) = result.iter_mut().find(|(key, _)| *key == prefix) {
            entry.1 = Some(folder);
        }
    }
    result.into_iter().filter_map(|(key, value)| value.map(|value| (key, value))).collect()
}

impl Model {
    /// The popup's actions, filtered by the pattern (`LazyActionsHolder`): with one, only the
    /// actions whose text matches, without separators; and the best match.
    fn matched_actions(&self, matcher: Option<&Matcher>) -> (Vec<(usize, Option<&ActionRow>)>, Option<SharedString>) {
        // `needFilter`: without "Show Actions in Search Results" the actions aren't matched.
        let Some(matcher) = matcher.filter(|_| self.filter_actions) else {
            return (self.actions.iter().enumerate().map(|(index, action)| (index, action.as_ref())).collect(), None);
        };
        let mut top: Option<(SharedString, i32)> = None;
        let mut matched = Vec::new();
        for (index, action) in self.actions.iter().enumerate() {
            let Some(action) = action else { continue };
            let Some(degree) = matcher.degree(&action.text) else { continue };
            matched.push((index, Some(action)));
            if top.as_ref().is_none_or(|(_, best)| *best < degree) {
                top = Some((action.id.clone(), degree));
            }
        }
        (matched, top.map(|(id, _)| id))
    }

    /// `getRefComparator`: the current branch, then favorites, then (grouping) names with folders,
    /// then by name.
    fn sorted(&self, kind: RefKind, names: &[String], cx: &App) -> Vec<String> {
        let mut sorted = names.to_vec();
        sorted.sort_by(|a, b| {
            let key =
                |name: &str| (!self.refs.is_current(kind, name), !is_favorite(kind, name, cx), !(self.grouping && name.contains('/')));
            key(a).cmp(&key(b)).then_with(|| jolt_ui::strings::natural_compare(a, b))
        });
        sorted
    }

    /// A group's refs that match, and the best match (`LazyRefsSubtreeHolder`).
    fn matched_refs(&self, ty: RefType, matcher: Option<&Matcher>, except: &[String], cx: &App) -> (Vec<String>, Option<String>) {
        let names = match ty {
            RefType::Recent if self.show_recent => self.refs.recent.clone(),
            RefType::Recent => Vec::new(),
            RefType::Local => self.sorted(RefKind::LocalBranch, &self.refs.locals, cx),
            RefType::Remote => self.sorted(RefKind::RemoteBranch, &self.refs.remotes, cx),
            RefType::Tags if self.show_tags => self.sorted(RefKind::Tag, &self.refs.tags, cx),
            RefType::Tags => Vec::new(),
        };
        // `match`: without a pattern every ref, the except filter unapplied.
        let Some(matcher) = matcher else { return (names, None) };
        let mut top: Option<(String, i32)> = None;
        let mut matched = Vec::new();
        for name in names {
            if except.contains(&name) {
                continue;
            }
            let Some(degree) = matcher.degree(&name) else { continue };
            if top.as_ref().is_none_or(|(_, best)| *best < degree) {
                top = Some((name.clone(), degree));
            }
            matched.push(name);
        }
        (matched, top.map(|(name, _)| name))
    }

    /// The repository's folders that show, and how many don't. All that match do.
    fn matched_folders(&self, matcher: Option<&Matcher>) -> (Vec<&Folder>, usize) {
        if let Some(matcher) = matcher {
            return (self.folders.iter().filter(|folder| matcher.degree(&folder.name).is_some()).collect(), 0);
        }
        let (own, linked): (Vec<_>, Vec<_>) = self.folders.iter().partition(|folder| folder.is_main);
        let shown = if self.shows_all_folders { linked.len() } else { SHOWN_WORKTREES };
        let rest = linked.len().saturating_sub(shown);
        (own.into_iter().chain(linked.into_iter().take(shown)).collect(), rest)
    }

    /// The nodes of a group or folder (`buildBranchTreeNodes`); a folder's sorted by
    /// `getSubTreeComparator`: current and favorite refs, folders, then the other refs.
    fn nodes(&self, ty: RefType, entries: Vec<(String, Subtree)>, path: &[String], cx: &App) -> Vec<TreeNode<Node>> {
        let kind = ty.kind();
        let mut nodes: Vec<TreeNode<Node>> = entries
            .into_iter()
            .map(|(key, value)| match value {
                Subtree::Ref(name) => TreeNode::leaf(Node::Ref(ty, name)),
                Subtree::Folder(children) => {
                    let mut folder = path.to_vec();
                    folder.push(key);
                    let children = self.nodes(ty, children, &folder, cx);
                    TreeNode::branch(Node::Folder(ty, folder), children)
                }
            })
            .collect();
        if !path.is_empty() {
            nodes.sort_by_key(|node| match &node.id {
                Node::Ref(_, name) => (!self.refs.is_current(kind, name) && !is_favorite(kind, name, cx), false),
                _ => (false, true),
            });
        }
        nodes
    }

    /// The path to a ref (`createTreePathFor`): a local branch under Recent when the tree has it.
    fn path_to(&self, ty: RefType, name: &str) -> Vec<Node> {
        let mut path = vec![Node::Group(ty)];
        if self.grouping {
            let parts: Vec<String> = name.split('/').map(str::to_owned).collect();
            for end in 1..parts.len() {
                path.push(Node::Folder(ty, parts[..end].to_vec()));
            }
        }
        path
    }

    /// `rebuild` and `getTopLevelNodes`, with `getPreferredSelection` and the nodes
    /// `traverseNodesAndExpand` expands.
    fn build(&self, matcher: Option<&Matcher>, cx: &App) -> Built {
        let (actions, top_action) = self.matched_actions(matcher);
        let (recent, recent_top) = self.matched_refs(RefType::Recent, matcher, &[], cx);
        let recent_all = if self.show_recent { self.refs.recent.clone() } else { Vec::new() };
        let (local, local_top) = self.matched_refs(RefType::Local, matcher, &recent_all, cx);
        let (remote, remote_top) = self.matched_refs(RefType::Remote, matcher, &[], cx);
        let (tags, tags_top) = self.matched_refs(RefType::Tags, matcher, &[], cx);
        let groups: Vec<(RefType, Vec<String>)> =
            [(RefType::Recent, recent), (RefType::Local, local), (RefType::Remote, remote), (RefType::Tags, tags)]
                .into_iter()
                .filter(|(_, refs)| !refs.is_empty())
                .collect();
        let mut roots: Vec<TreeNode<Node>> = Vec::new();
        for (index, action) in &actions {
            roots.push(match action {
                Some(action) => TreeNode::leaf(Node::Action(action.id.clone())),
                None => TreeNode::leaf(Node::Separator(*index)),
            });
        }
        let (folders, more) = self.matched_folders(matcher);
        // `addSeparatorIfNeeded`.
        if !(groups.is_empty() && folders.is_empty()) && roots.last().is_some_and(|last| !matches!(last.id, Node::Separator(_))) {
            roots.push(TreeNode::leaf(Node::Separator(self.actions.len())));
        }
        if !folders.is_empty() {
            let mut nodes: Vec<_> = folders.iter().map(|folder| TreeNode::leaf(Node::Worktree(folder.root.clone()))).collect();
            nodes.extend((more > 0).then(|| TreeNode::leaf(Node::MoreWorktrees)));
            roots.push(TreeNode::branch(Node::Worktrees, nodes));
        }
        let has_recent = groups.iter().any(|(ty, _)| *ty == RefType::Recent);
        for (ty, refs) in &groups {
            let parts = refs
                .iter()
                .map(|name| {
                    let parts = if self.grouping { name.split('/').map(str::to_owned).collect() } else { vec![name.clone()] };
                    (parts, name.clone())
                })
                .collect();
            roots.push(TreeNode::branch(Node::Group(*ty), self.nodes(*ty, build_subtree(parts), &[], cx)));
        }
        // A local branch's node: under Recent where the tree has Recent.
        let local_node = |name: &str| {
            let ty = if has_recent { RefType::Recent } else { RefType::Local };
            (ty, name.to_owned())
        };
        let top_ref = match matcher {
            None => self.refs.current.as_deref().map(local_node).map(|(ty, name)| Node::Ref(ty, name)),
            Some(_) => recent_top
                .map(|name| Node::Ref(RefType::Recent, name))
                .or_else(|| {
                    local_top.map(|name| {
                        let (ty, name) = local_node(&name);
                        Node::Ref(ty, name)
                    })
                })
                .or_else(|| remote_top.map(|name| Node::Ref(RefType::Remote, name)))
                .or_else(|| tags_top.map(|name| Node::Ref(RefType::Tags, name))),
        };
        // A branch that another folder has can only be gone to.
        let others = folders.iter().filter(|folder| folder.root != self.here);
        let top_folder = matcher.and_then(|matcher| others.rev().max_by_key(|folder| matcher.degree(&folder.name)));
        let preferred = top_action.map(Node::Action).or_else(|| Some(Node::Worktree(top_folder?.root.clone()))).or_else(|| top_ref.clone());
        // `traverseNodesAndExpand`: the current branch and the recent ones.
        let mut expand = vec![Node::Worktrees];
        let mut expand_to = |ty: RefType, name: &str| expand.extend(self.path_to(ty, name));
        if let Some(current) = &self.refs.current {
            let (ty, name) = local_node(current);
            expand_to(ty, &name);
        }
        if has_recent {
            for name in &recent_all {
                expand_to(RefType::Recent, name);
            }
        }
        if let Some(Node::Ref(ty, name)) = top_ref.as_ref().filter(|_| !matches!(preferred, Some(Node::Action(_)))) {
            expand.extend(self.path_to(*ty, name));
        }
        Built { roots, preferred, expand }
    }

    /// `calculateTopLevelVisibleRows` + 1, at most 20: the top nodes and Recent's (or Local's).
    fn visible_rows(&self, built: &Built) -> usize {
        let group = if self.show_recent { RefType::Recent } else { RefType::Local };
        let children = built.roots.iter().find(|node| node.id == Node::Group(group)).map_or(0, |node| node.children.len());
        let folders = built.roots.iter().find(|node| node.id == Node::Worktrees).map_or(0, |node| node.children.len());
        (built.roots.len() + children + folders + 1).min(MAX_VISIBLE_ROWS)
    }

    fn action(&self, id: &str) -> Option<&ActionRow> {
        self.actions.iter().flatten().find(|action| action.id.as_ref() == id)
    }
}

/// The speed search's matcher (`GitBranchesPopupStepBase.setSearchPattern`:
/// `NameUtil.buildMatcher("*" + pattern)` in a `GitBranchesMatcherWrapper`).
struct Matcher(jolt_ui::name_matcher::MinusculeMatcher);

/// `GitBranchesMatcherWrapper.MATCH_OFFSET`.
const MATCH_OFFSET: i32 = 10000;

impl Matcher {
    fn new(pattern: &str) -> Option<Self> {
        // A lone "/" filters nothing; the pattern is trimmed, "otherwise Character.isSpaceChar
        // would affect filtering".
        if pattern.is_empty() || pattern == "/" {
            return None;
        }
        let pattern = pattern.trim();
        Some(Self(jolt_ui::name_matcher::build_matcher(&format!("*{pattern}"), jolt_ui::name_matcher::MatchingMode::IgnoreCase)))
    }

    /// The match's degree (`matchingDegree(name, false, fragments)`), raised the earlier the match
    /// starts (`GitBranchesMatcherWrapper`); none for a name that doesn't match.
    fn degree(&self, name: &str) -> Option<i32> {
        let fragments = self.0.matching_fragments(name)?;
        let degree = self.0.matching_degree_with_fragments(name, false, Some(&fragments));
        Some(fragments.first().map_or(degree, |first| degree + MATCH_OFFSET - first.start as i32))
    }

    /// The matched ranges of `text`, by characters.
    fn fragments(&self, text: &str) -> Vec<std::ops::Range<usize>> {
        self.0.matching_fragments(text).unwrap_or_default()
    }
}

/// What the renderer reads: the model and the pattern its matches are highlighted for.
struct Shared {
    model: Model,
    matcher: Option<Matcher>,
    /// The popup, which a click on a ref's icon tells to toggle its favorite.
    popup: Option<WeakEntity<BranchesPopup>>,
}

pub(crate) struct BranchesPopup {
    repository: Repository,
    shared: Rc<RefCell<Shared>>,
    tree: Entity<Tree<Node>>,
    search: Entity<TextField>,
    /// The pattern last applied, and the debounce timer of the next.
    applied: String,
    filter_task: Option<Task<()>>,
    /// What was opened while the popup shows and not closed again, also where the filter leaves it out (`expandedPaths`).
    opened: HashSet<Node>,
    workbench: WeakEntity<Workbench>,
    owner: AnyWindowHandle,
    window: Option<AnyWindowHandle>,
    mouse: Entity<WindowMouse>,
    /// A branch's actions, open to the right, and the branch.
    submenu: Option<(Node, WindowHandle<ListPopup>)>,
    /// The header's Settings menu while it shows.
    settings_menu: Option<WindowHandle<ListPopup>>,
    /// The tracked branch's actions, a step past the branch's.
    tracked_menu: Option<WindowHandle<ListPopup>>,
    closed: bool,
    /// Whether the workbench's fetch runs, to read the refs again when it ends.
    fetching: bool,
    focus_handle: FocusHandle,
}

pub(crate) enum BranchesPopupEvent {
    Closed,
}

impl gpui::EventEmitter<BranchesPopupEvent> for BranchesPopup {}

impl Focusable for BranchesPopup {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.tree.focus_handle(cx)
    }
}

/// The popup's actions as rows: its own group, a separator, the branch list's, a separator
/// (`topLevelItems`).
fn action_rows(top: Vec<MenuEntry>, list: Vec<MenuEntry>) -> Vec<Option<ActionRow>> {
    let mut rows = Vec::new();
    for group in [top, list] {
        let items: Vec<Option<ActionRow>> = group
            .into_iter()
            .map(|entry| match entry {
                MenuEntry::Separator | MenuEntry::Header(_) => None,
                MenuEntry::Item(item) => Some(ActionRow {
                    id: item.id,
                    text: item.text,
                    icon: match item.icon {
                        MenuIcon::Path(path) => Some(path),
                        _ => None,
                    },
                    shortcut: item.shortcut,
                    enabled: item.enabled,
                }),
            })
            .collect();
        if items.iter().any(Option::is_some) {
            rows.extend(items);
            rows.push(None);
        }
    }
    rows
}

/// The folders with the open ones before the others, as in the list of projects.
fn open_first(mut folders: Vec<Folder>, cx: &App) -> Vec<Folder> {
    folders.sort_by_key(|folder| !folder.is_main && crate::OpenProjects::at(&folder.root, cx).is_none());
    folders
}

impl BranchesPopup {
    /// Reads the refs in the background, then shows the popup at `position` in `window`, or
    /// centered in it (`GitBranchesAction`: `showCenteredInCurrentWindow`).
    pub fn show(
        repository: Repository,
        root: std::path::PathBuf,
        workbench: WeakEntity<Workbench>,
        position: Option<gpui::Point<gpui::Pixels>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let owner = window.window_handle();
        let staging = crate::VcsSettings::get(cx).staging_area;
        let read = {
            let repository = repository.clone();
            cx.background_spawn(async move {
                let refs = RefsState::read(&repository);
                let context = crate::context_menus::FileContext::read(&root, false, staging);
                (refs, worktrees::folders(&repository), context)
            })
        };
        cx.spawn(async move |cx| {
            let (refs, folders, context) = read.await;
            cx.update(|cx| {
                cx.update_window(owner, |_, window, cx| Self::open(repository, refs, folders, &context, workbench, position, window, cx))
                    .ok();
            });
        })
        .detach();
    }

    fn open(
        repository: Repository,
        refs: RefsState,
        folders: Vec<Folder>,
        context: &crate::context_menus::FileContext,
        workbench: WeakEntity<Workbench>,
        position: Option<gpui::Point<gpui::Pixels>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (top, list) = crate::context_menus::branches_popup_actions(context, cx);
        let mut model = Model {
            actions: action_rows(top, list),
            refs,
            here: repository.root().to_owned(),
            folders: open_first(folders, cx),
            shows_all_folders: false,
            filter_actions: true,
            grouping: true,
            show_recent: true,
            show_tags: true,
        };
        model.apply(PopupSettings::load(repository.root()));
        let built = model.build(None, cx);
        let rows = model.visible_rows(&built);
        let root_count = built.roots.len();
        let width = MIN_WIDTH.max(Self::actions_width(&model, window, cx));
        let row_height: f32 = jolt_ui::current_theme::list::row_height(cx.theme()).into();
        // `JBViewport.getPreferredScrollableViewportSize`: the visible rows and the tree's top
        // inset, and half a row more where the tree, laid out before it expands, has another
        // count of rows.
        let extra = if root_count != rows { (row_height / 2.).floor() } else { 0. };
        let header = DRAG_AREA_HEIGHT + 2. * DRAG_AREA_BORDER + search_field::height(cx);
        let height = MIN_HEIGHT.max(header + TREE_TOP + rows as f32 * row_height + extra);
        let bounds = window.bounds();
        // `showCenteredInCurrentWindow`, unless placed.
        let origin = match position {
            Some(position) => bounds.origin + position,
            None => jolt_ui::popup_window::centered(bounds, size(width, height), cx),
        };
        let options = gpui::WindowOptions {
            window_bounds: Some(gpui::WindowBounds::Windowed(Bounds::new(origin, size(px(width), px(height))))),
            titlebar: None,
            focus: true,
            kind: jolt_ui::popup_window::kind(window),
            is_movable: true,
            is_resizable: false,
            is_minimizable: false,
            window_background: gpui::WindowBackgroundAppearance::Transparent,
            ..Default::default()
        };
        let owner = window.window_handle();
        let owned = jolt_ui::popup_window::Owned::by(window);
        cx.open_window(options, move |window, cx| {
            // A heavyweight popup (`AbstractPopup.show`), showing the default border.
            let border = jolt_ui::popup_window::default_border(cx);
            jolt_ui::popup_window::configure(window, jolt_ui::popup_window::PopupCornerType::RoundedWindow, Some(border), cx);
            let popup = cx.new(|cx| Self::new(repository, model, built, workbench, owner, window, cx));
            popup.update(cx, |_, cx| owned.hold_in(window, cx));
            let focus = popup.read(cx).tree.focus_handle(cx);
            window.focus(&focus, cx);
            popup
        })
        .detach();
    }

    fn new(
        repository: Repository,
        model: Model,
        built: Built,
        workbench: WeakEntity<Workbench>,
        owner: AnyWindowHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let shared = Rc::new(RefCell::new(Shared { model, matcher: None, popup: Some(cx.weak_entity()) }));
        let row_height: f32 = jolt_ui::current_theme::list::row_height(cx.theme()).into();
        let layout = TreeLayout {
            inset_left: TREE_LEFT,
            inset_right: 0.,
            inset_top: TREE_TOP,
            inset_bottom: 0.,
            row_height,
            default_row_height: row_height,
            ..TreeLayout::from_theme(cx)
        };
        let renderer = {
            let shared = shared.clone();
            // The row is drawn from the popup's shared state, which isn't an entity, so the hint
            // can draw it too.
            move |row: &TreeRow<Node>, state: CellState, _: &mut Window, _: &mut App| -> jolt_ui::tree::CellPainter {
                let (shared, row) = (shared.clone(), row.clone());
                Rc::new(move |window, cx| render_row(&shared.borrow(), &row, state.clone(), window, cx))
            }
        };
        let tree = cx.new(|cx| {
            let mut tree = Tree::new(layout, renderer, cx).popup(true).smart_expander(true).selection_always_focused(true);
            tree.set_separators(|node| matches!(node, Node::Separator(_)));
            let measured = shared.clone();
            // `WizardPopup`: its scroll pane has no horizontal bar.
            tree.set_shrinking_rows(move |row, window, cx| {
                RowContent::new(&row.id, &measured.borrow().model, false, cx).map_or(0., |content| content.width(window, cx))
            });
            // `BranchesTree.convertValueToText`: a branch's whole name, and what the row says of the rest.
            let texts = shared.clone();
            tree.set_copied_text(move |path, cx| match path.last() {
                Some(Node::Ref(RefType::Recent | RefType::Local | RefType::Remote, name)) => name.clone(),
                Some(node) => RowContent::new(node, &texts.borrow().model, false, cx).map_or_else(String::new, |row| row.text),
                None => String::new(),
            });
            let controls = shared.clone();
            tree.set_custom_controls(move |node| match node {
                Node::Action(id) => controls.borrow().model.action(id).and_then(|action| action.icon.clone()),
                _ => None,
            });
            tree
        });
        cx.subscribe_in(&tree, window, |this, _, event: &TreeEvent<Node>, window, cx| match event {
            TreeEvent::Activated(node) => this.choose(node.clone(), true, window, cx),
            TreeEvent::Opened(node) => this.choose(node.clone(), false, window, cx),
            TreeEvent::ExpansionChanged(node) => {
                if this.tree.read(cx).is_expanded(node) {
                    this.opened.insert(node.clone());
                } else {
                    this.opened.remove(node);
                }
            }
            TreeEvent::SelectionChanged(_) | TreeEvent::ContextMenu { .. } | TreeEvent::Entered(_) | TreeEvent::Edited { .. } => {}
        })
        .detach();
        let search = cx.new(TextField::new);
        cx.subscribe_in(&search, window, |this, _, _: &TextFieldEvent, window, cx| this.pattern_changed(window, cx)).detach();
        // `AbstractPopup`'s focus listener: the popup closes when the focus leaves it and its step.
        cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.focus_left(cx);
            }
        })
        .detach();
        // `subscribeOnUpdates`: the refs are read again when the repository changes, as a fetch
        // changes the remote branches and the counters.
        let fetching = workbench.upgrade().is_some_and(|workbench| workbench.read(cx).is_fetching());
        if let Some(entity) = workbench.upgrade() {
            cx.observe(&entity, |this, workbench, cx| {
                let fetching = workbench.read(cx).is_fetching();
                if this.fetching && !fetching {
                    this.reload(cx);
                }
                this.fetching = fetching;
            })
            .detach();
        }
        let mut popup = Self {
            repository,
            shared,
            tree,
            search,
            applied: String::new(),
            filter_task: None,
            opened: HashSet::new(),
            workbench,
            owner,
            window: Some(window.window_handle()),
            mouse: cx.new(|_| WindowMouse::default()),
            submenu: None,
            settings_menu: None,
            tracked_menu: None,
            closed: false,
            fetching,
            focus_handle: cx.focus_handle(),
        };
        cx.on_release(|this, cx| drop(this.workbench.update(cx, |workbench, cx| workbench.branches_popup_closed(cx)))).detach();
        popup.show_built(built, cx);
        popup.restore_tree(cx);
        popup
    }

    /// `GitBranchesPopupTreeStateHolder.applyStateTo`.
    fn restore_tree(&mut self, cx: &mut Context<Self>) {
        let kept = jolt_settings::ProjectProperties::get(self.repository.root(), TREE_STATE_KEY);
        let Some(kept) = kept.and_then(|kept| serde_json::from_value::<Vec<Vec<String>>>(kept).ok()) else { return };
        self.tree.update(cx, |tree, cx| {
            for length in [1, 2] {
                let is_kept =
                    |node: &Node| kept_path(node).is_some_and(|path| path.len() == length && kept.iter().any(|kept| *kept == path));
                let open: Vec<_> = tree.rows().iter().map(|row| row.id.clone()).filter(is_kept).collect();
                // One by one for `SmartExpander`, which opens the only folder in a group with it.
                for node in open {
                    tree.set_expanded(node, true, cx);
                }
            }
        });
    }

    /// `GitBranchesPopupTreeStateHolder.saveStateFrom`.
    fn keep_tree(&self, cx: &App) {
        let tree = self.tree.read(cx);
        let open: Vec<_> = tree.rows().iter().filter(|row| tree.is_expanded(&row.id)).filter_map(|row| kept_path(&row.id)).collect();
        jolt_settings::ProjectProperties::set(self.repository.root(), TREE_STATE_KEY, serde_json::json!(open));
    }

    /// The widest action row (`JTree.getPreferredSize` over the rows shown before expanding):
    /// the renderer's start, the text, the shortcut and the borders.
    fn actions_width(model: &Model, window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let width = |text: &str| f32::from(java_string_width(text, &font, theme.ui_font_size, window));
        let layout = TreeLayout { inset_left: TREE_LEFT, ..TreeLayout::from_theme(cx) };
        model
            .actions
            .iter()
            .flatten()
            .map(|action| {
                let text = ColoredCell::text_x(false)
                    + width(&action.text)
                    + jolt_ui::colored_text::TEXT_BORDER
                    + jolt_ui::colored_text::IPAD_LEFT;
                let shortcut = action.shortcut.as_ref().map_or(0., |shortcut| SECONDARY_GAP + width(shortcut) + SELECTION_INNER_RIGHT);
                layout.renderer_x(1) + text + shortcut + CELL_RIGHT
            })
            .fold(0., f32::max)
    }

    /// Shows a built tree: its roots, the expansions, and the selection (`afterShow`,
    /// `applySearchPattern`).
    fn show_built(&mut self, built: Built, cx: &mut Context<Self>) {
        let filtering = self.shared.borrow().matcher.is_some();
        // `expandPreviouslyExpandedBranches`.
        self.opened.extend(self.tree.read(cx).expanded().iter().cloned());
        let opened = self.opened.clone();
        self.tree.update(cx, |tree, cx| {
            tree.set_roots(built.roots, cx);
            let mut expanded: HashSet<Node> = built.expand.into_iter().collect();
            expanded.extend(opened);
            tree.set_expanded_set(expanded, cx);
            // `selectPreferred`: the preferred node, else the first leaf.
            let shown = built.preferred.filter(|node| tree.rows().iter().any(|row| &row.id == node));
            let first_leaf = || tree.rows().iter().find(|row| row.leaf && !matches!(row.id, Node::Separator(_))).map(|row| row.id.clone());
            let selection = shown.or_else(first_leaf);
            tree.select(selection, cx);
            let empty = if filtering { "Nothing found" } else { "Branch not found" };
            tree.set_empty_text(Some(empty.into()), cx);
        });
    }

    fn pattern_changed(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        // `onSpeedSearchPatternChanged`, debounced (`FILTER_DEBOUNCE_MS`).
        self.filter_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FILTER_DEBOUNCE).await;
            this.update(cx, |this, cx| this.apply_pattern(cx)).ok();
        }));
    }

    /// `applySearchPattern`.
    fn apply_pattern(&mut self, cx: &mut Context<Self>) {
        let pattern = self.search.read(cx).text().trim_end().to_owned();
        if pattern == self.applied {
            return;
        }
        self.applied = pattern.clone();
        let built = {
            let mut shared = self.shared.borrow_mut();
            shared.matcher = Matcher::new(&pattern);
            shared.model.build(shared.matcher.as_ref(), cx)
        };
        self.close_submenu(cx);
        self.show_built(built, cx);
        // `overrideBuiltInAction`: while the filter holds.
        let is_ref: Option<Rc<dyn Fn(&Node) -> bool>> =
            (!pattern.is_empty()).then(|| Rc::new(|node: &Node| matches!(node, Node::Ref(..) | Node::Worktree(_))) as _);
        self.tree.update(cx, |tree, _| tree.set_stops_at_leaves(is_ref));
        cx.notify();
    }

    /// `handleSelect`: an action runs and the popup closes; a branch opens its actions. A group or
    /// folder only toggles, which the tree does.
    fn choose(&mut self, node: Node, final_choice: bool, window: &mut Window, cx: &mut Context<Self>) {
        match node {
            Node::Action(id) => {
                let enabled = self.shared.borrow().model.action(&id).is_some_and(|action| action.enabled);
                if final_choice && enabled {
                    self.close(cx);
                    self.run_action(id, cx);
                }
            }
            Node::Ref(ty, name) => self.open_submenu(ty, name, window, cx),
            Node::Worktree(folder) if final_choice => {
                self.close(cx);
                cx.defer(move |cx| crate::open_or_activate(folder, cx));
            }
            Node::MoreWorktrees if final_choice => {
                let next = {
                    let model = &mut self.shared.borrow_mut().model;
                    model.shows_all_folders = true;
                    model.folders.iter().filter(|folder| !folder.is_main).nth(SHOWN_WORKTREES).map(|folder| folder.root.clone())
                };
                self.rebuild_keeping_state(cx);
                self.tree.update(cx, |tree, cx| tree.select(next.map(Node::Worktree), cx));
            }
            _ => {}
        }
    }

    fn run_action(&self, id: SharedString, cx: &mut App) {
        let workbench = self.workbench.clone();
        cx.update_window(self.owner, move |_, window, cx| {
            workbench.update(cx, |this, cx| this.perform_vcs_action(&id, window, cx)).ok();
        })
        .ok();
    }

    /// `handleNextStep`: the branch's actions at the popup's right edge, level with its row.
    fn open_submenu(&mut self, ty: RefType, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let node = Node::Ref(ty, name.clone());
        if self.submenu.as_ref().is_some_and(|(open, _)| *open == node) {
            return;
        }
        self.close_submenu(cx);
        let entries = branch_menu(ty, &name, (ty, &name), &self.shared.borrow().model.refs, cx);
        let style = ListStyle { nested: true, ..ListStyle::actions() };
        let list = cx.new(|cx| ListPopup::new(None, entries, cx).with_style(style));
        let list_size = list.read(cx).size_for_window(window, cx);
        let Some(row_top) = self.tree.read(cx).selected_row_top() else { return };
        let bounds = window.bounds();
        let origin = jolt_ui::list_popup::step_position(bounds, row_top, list_size, cx);
        let options = gpui::WindowOptions {
            window_bounds: Some(gpui::WindowBounds::Windowed(Bounds::new(origin, size(px(list_size.width), px(list_size.height))))),
            titlebar: None,
            focus: true,
            kind: jolt_ui::popup_window::kind(window),
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            window_background: gpui::WindowBackgroundAppearance::Transparent,
            ..Default::default()
        };
        let (ty_chosen, name_chosen) = (ty, name.clone());
        let step = list.downgrade();
        cx.subscribe(&list, move |this, _, event: &ListPopupEvent, cx| match event {
            // The tracked branch's actions open a step further.
            ListPopupEvent::Chosen(id) if id.as_ref() == TRACKED_BRANCH => {
                let tracked = this.shared.borrow().model.refs.upstreams.get(&name_chosen).cloned();
                if let Some(tracked) = tracked {
                    this.open_tracked(name_chosen.clone(), tracked, step.clone(), cx);
                }
            }
            ListPopupEvent::Chosen(id) => {
                this.close(cx);
                this.run_branch_action(id, ty_chosen, &name_chosen, cx);
            }
            ListPopupEvent::Step(_) | ListPopupEvent::More(_) | ListPopupEvent::Hovered => {}
            ListPopupEvent::Dismissed => this.close_submenu_and_refocus(cx),
        })
        .detach();
        let this = cx.weak_entity();
        let root = list.clone();
        let task = cx.open_window(options, move |window, cx| {
            // A heavyweight popup (`AbstractPopup.show`), showing the default border.
            let border = jolt_ui::popup_window::default_border(cx);
            jolt_ui::popup_window::configure(window, jolt_ui::popup_window::PopupCornerType::RoundedWindow, Some(border), cx);
            root.update(cx, |_, cx| {
                cx.observe_window_activation(window, move |_, window, cx| {
                    if !window.is_window_active() {
                        this.update(cx, |this, cx| this.focus_left(cx)).ok();
                    }
                })
                .detach();
            });
            let focus = root.focus_handle(cx);
            window.focus(&focus, cx);
            root
        });
        let this = cx.weak_entity();
        cx.spawn(async move |_, cx| {
            let Ok(handle) = task.await else { return };
            this.update(cx, |popup, cx| {
                if popup.closed {
                    cx.defer(move |cx| {
                        handle.update(cx, |_, window, _| window.remove_window()).ok();
                    });
                } else {
                    popup.submenu = Some((node, handle));
                }
            })
            .ok();
        })
        .detach();
    }

    fn close_submenu(&mut self, cx: &mut App) {
        self.close_tracked(cx);
        if let Some((_, handle)) = self.submenu.take() {
            cx.defer(move |cx| {
                handle.update(cx, |_, window, _| window.remove_window()).ok();
            });
        }
    }

    /// `GitTrackedBranchActionGroup`'s step: the tracked remote branch's actions, at the branch's
    /// actions' right edge less `STEP_X_PADDING`, level with its row.
    fn open_tracked(&mut self, local: String, tracked: String, step: WeakEntity<ListPopup>, cx: &mut Context<Self>) {
        if self.tracked_menu.is_some() {
            return;
        }
        let Some((_, parent)) = self.submenu else { return };
        let Some(step) = step.upgrade() else { return };
        let Some(row_top) = step.read(cx).selected_row_top(cx) else { return };
        let Ok(parent_bounds) = parent.update(cx, |_, window, _| window.bounds()) else { return };
        let entries = branch_menu(RefType::Remote, &tracked, (RefType::Local, &local), &self.shared.borrow().model.refs, cx);
        let style = ListStyle { nested: true, ..ListStyle::actions() };
        let list = cx.new(|cx| ListPopup::new(None, entries, cx).with_style(style));
        let Ok(list_size) = parent.update(cx, |_, window, cx| list.read(cx).size_for_window(window, cx)) else { return };
        let origin = jolt_ui::list_popup::step_position(parent_bounds, px(row_top), list_size, cx);
        let options = gpui::WindowOptions {
            window_bounds: Some(gpui::WindowBounds::Windowed(Bounds::new(origin, size(px(list_size.width), px(list_size.height))))),
            titlebar: None,
            focus: true,
            kind: jolt_ui::popup_window::kind_in(Some(parent.into())),
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            window_background: gpui::WindowBackgroundAppearance::Transparent,
            ..Default::default()
        };
        let chosen = tracked.clone();
        cx.subscribe(&list, move |this, _, event: &ListPopupEvent, cx| match event {
            ListPopupEvent::Chosen(id) => {
                this.close(cx);
                if UNWRAPPED_ACTIONS.contains(&id.as_ref()) {
                    this.run_branch_action(id, RefType::Local, &local, cx);
                } else {
                    this.run_branch_action(id, RefType::Remote, &chosen, cx);
                }
            }
            // Back to the branch's actions.
            ListPopupEvent::Step(_) | ListPopupEvent::More(_) | ListPopupEvent::Hovered => {}
            ListPopupEvent::Dismissed => {
                this.close_tracked(cx);
                if let Some((_, parent)) = this.submenu {
                    cx.defer(move |cx| {
                        parent
                            .update(cx, |list, window, cx| {
                                window.activate_window();
                                window.focus(&list.focus_handle(cx), cx);
                            })
                            .ok();
                    });
                }
            }
        })
        .detach();
        let this = cx.weak_entity();
        let root = list.clone();
        let task = cx.open_window(options, move |window, cx| {
            // A heavyweight popup (`AbstractPopup.show`), showing the default border.
            let border = jolt_ui::popup_window::default_border(cx);
            jolt_ui::popup_window::configure(window, jolt_ui::popup_window::PopupCornerType::RoundedWindow, Some(border), cx);
            root.update(cx, |_, cx| {
                cx.observe_window_activation(window, move |_, window, cx| {
                    if !window.is_window_active() {
                        this.update(cx, |this, cx| this.focus_left(cx)).ok();
                    }
                })
                .detach();
            });
            let focus = root.focus_handle(cx);
            window.focus(&focus, cx);
            root
        });
        let this = cx.weak_entity();
        cx.spawn(async move |_, cx| {
            let Ok(handle) = task.await else { return };
            this.update(cx, |popup, cx| {
                if popup.closed || popup.submenu.is_none() {
                    cx.defer(move |cx| {
                        handle.update(cx, |_, window, _| window.remove_window()).ok();
                    });
                } else {
                    popup.tracked_menu = Some(handle);
                }
            })
            .ok();
        })
        .detach();
    }

    fn close_tracked(&mut self, cx: &mut App) {
        if let Some(handle) = self.tracked_menu.take() {
            cx.defer(move |cx| {
                handle.update(cx, |_, window, _| window.remove_window()).ok();
            });
        }
    }

    /// Escape or Left in the branch's actions: back to the popup.
    fn close_submenu_and_refocus(&mut self, cx: &mut Context<Self>) {
        self.close_submenu(cx);
        if let Some(window) = self.window {
            let tree = self.tree.clone();
            cx.defer(move |cx| {
                window
                    .update(cx, |_, window, cx| {
                        window.activate_window();
                        window.focus(&tree.focus_handle(cx), cx);
                    })
                    .ok();
            });
        }
    }

    /// A window of the popup lost the focus: once it settles, the popup closes unless the focus
    /// went to the popup or its step (`AbstractPopup`'s `myFocusListener`); a click back in the
    /// popup closes the step.
    fn focus_left(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(50)).await;
            this.update(cx, |this, cx| {
                if this.closed {
                    return;
                }
                let active = |handle: Option<AnyWindowHandle>, cx: &mut App| {
                    handle.and_then(|handle| handle.update(cx, |_, window, _| window.is_window_active()).ok()).unwrap_or(false)
                };
                let popup_active = active(this.window, cx);
                let submenu_active = active(this.submenu.as_ref().map(|(_, handle)| (*handle).into()), cx);
                let settings_active = active(this.settings_menu.map(Into::into), cx);
                let tracked_active = active(this.tracked_menu.map(Into::into), cx);
                if popup_active {
                    this.close_submenu(cx);
                } else if submenu_active {
                    // Back in the branch's actions: the step past them closes.
                    this.close_tracked(cx);
                } else if !settings_active && !tracked_active {
                    // `AbstractPopup.cancel` only hides the window: the focus goes back if the popup had it.
                    this.close_and(false, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.close_and(true, cx);
    }

    fn close_and(&mut self, activate_owner: bool, cx: &mut Context<Self>) {
        if self.closed {
            return;
        }
        self.closed = true;
        self.keep_tree(cx);
        self.close_submenu(cx);
        if let Some(handle) = self.settings_menu.take() {
            cx.defer(move |cx| {
                handle.update(cx, |_, window, _| window.remove_window()).ok();
            });
        }
        if let Some(window) = self.window.take() {
            cx.defer(move |cx| {
                window.update(cx, |_, window, _| window.remove_window()).ok();
            });
        }
        if activate_owner {
            let owner = self.owner;
            cx.defer(move |cx| {
                owner.update(cx, |_, window, _| window.activate_window()).ok();
            });
        }
        cx.emit(BranchesPopupEvent::Closed);
    }

    /// Runs a branch's action, chosen in its popup.
    fn run_branch_action(&mut self, id: &str, ty: RefType, name: &str, cx: &mut Context<Self>) {
        let refs = self.shared.borrow().model.refs.clone();
        run_ref_action(self.repository.clone(), &refs, self.workbench.clone(), self.owner, id, ty.kind(), name, cx);
    }

    /// For the debug port.
    pub(crate) fn describe(&self, cx: &App) -> String {
        let tree = self.tree.read(cx);
        let row = tree.selected().and_then(|id| tree.rows().iter().position(|row| row.id == *id));
        format!(
            "'{}' row {} of {}, {:?}",
            self.search.read(cx).text(),
            row.map_or(-1, |row| row as i64),
            tree.rows().len(),
            tree.selected()
        )
    }

    /// The shortcuts registered on the popup, whatever has the focus in it. Returns whether `stroke` is one.
    fn shortcut(&mut self, stroke: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        use jolt_ui::popup_menu::ActionKeystrokes;
        let has_it = |id: &str, cx: &App| {
            ActionKeystrokes::of(id, cx).first().is_some_and(|first| first.modifiers == stroke.modifiers && first.key == stroke.key)
        };
        // `closePopupOnTopLevelActionsShortcuts`: also those that the filter hides, and a disabled one closes it too.
        let top = self.shared.borrow().model.actions.iter().flatten().find(|action| has_it(&action.id, cx)).cloned();
        if let Some(ActionRow { id, enabled, .. }) = top {
            self.close(cx);
            if enabled {
                self.run_action(id, cx);
            }
            return true;
        }
        // `installSpeedSearchActions`: Cut, Paste, Undo and Redo work in the filter while the tree has the focus.
        if self.search.focus_handle(cx).is_focused(window) {
            return false;
        }
        let Some(id) = ["$Cut", "$Paste", "$Undo", "$Redo"].into_iter().find(|id| has_it(id, cx)) else { return false };
        let action = jolt_ui::PerformAction { id: id.into() };
        self.search.update(cx, |search, cx| search.perform(&action, window, cx));
        true
    }

    /// Typed characters go to the search field while the tree has the focus (`SpeedSearch`).
    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let search_focused = self.search.focus_handle(cx).is_focused(window);
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        match keystroke.key.as_str() {
            // `processKeyEvent`: Up, Down and Enter go to the tree.
            "up" | "down" | "enter" if search_focused => {
                window.focus(&self.tree.focus_handle(cx), cx);
                let down = keystroke.key == "down";
                match keystroke.key.as_str() {
                    "enter" => {
                        if let Some(node) = self.tree.read(cx).selected().cloned() {
                            self.choose(node, true, window, cx);
                        }
                    }
                    _ => self.tree.update(cx, |tree, cx| tree.press_arrow(down, cx)),
                }
                cx.stop_propagation();
            }
            // `GitBranchesPopupBase`: Escape clears the filter first.
            "escape" => {
                if self.search.read(cx).text().is_empty() {
                    self.close(cx);
                } else {
                    self.search.update(cx, |search, cx| search.set_text("", cx));
                }
                cx.stop_propagation();
            }
            // `GitDefaultBranchesPopup`: Space toggles the selected ref's favorite.
            "space" if !search_focused => {
                if let Some(Node::Ref(ty, name)) = self.tree.read(cx).selected().cloned() {
                    self.toggle_favorite(ty, &name, cx);
                }
                cx.stop_propagation();
            }
            "backspace" if !search_focused => {
                let mut text = self.search.read(cx).text().to_owned();
                if text.pop().is_some() {
                    self.search.update(cx, |search, cx| {
                        search.set_text(&text, cx);
                        search.move_to_end(cx);
                    });
                }
                cx.stop_propagation();
            }
            // `ACTION_FIND`: the search field takes the focus.
            "f" if modifiers.platform && !search_focused => {
                window.focus(&self.search.focus_handle(cx), cx);
                cx.stop_propagation();
            }
            _ if !search_focused && !modifiers.platform && !modifiers.control => {
                let Some(typed) = keystroke.key_char.as_deref().filter(|typed| !typed.chars().any(char::is_control)) else { return };
                // Whitespace is consumed (`processKeyEvent`).
                if typed.chars().all(char::is_whitespace) {
                    cx.stop_propagation();
                    return;
                }
                let text = format!("{}{typed}", self.search.read(cx).text());
                self.search.update(cx, |search, cx| {
                    search.set_text(&text, cx);
                    search.move_to_end(cx);
                });
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    /// Reads the refs again and rebuilds the tree, keeping what is expanded and selected.
    fn reload(&mut self, cx: &mut Context<Self>) {
        let repository = self.repository.clone();
        let read = cx.background_spawn(async move { (RefsState::read(&repository), worktrees::folders(&repository)) });
        cx.spawn(async move |this, cx| {
            let (refs, folders) = read.await;
            this.update(cx, |this, cx| {
                let folders = open_first(folders, cx);
                {
                    let model = &mut this.shared.borrow_mut().model;
                    (model.refs, model.folders) = (refs, folders);
                }
                this.rebuild_keeping_state(cx);
            })
            .ok();
        })
        .detach();
    }

    /// The tree built again for the model as it is now, its expansion and selection kept.
    fn rebuild_keeping_state(&mut self, cx: &mut Context<Self>) {
        let selected = self.tree.read(cx).selected().cloned();
        let built = {
            let shared = self.shared.borrow();
            shared.model.build(shared.matcher.as_ref(), cx)
        };
        let expanded = self.tree.read(cx).expanded().clone();
        self.tree.update(cx, |tree, cx| {
            tree.set_roots(built.roots, cx);
            tree.set_expanded_set(expanded, cx);
            tree.select(selected, cx);
        });
        cx.notify();
    }

    /// The Settings menu under its button (`showUnderneathOf`: 2 in from the button's left, at its
    /// bottom); a toggle changes the setting and the tree is built again.
    fn show_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_menu.is_some() {
            return;
        }
        let settings = self.shared.borrow().model.settings();
        let list = cx.new(|cx| ListPopup::new(None, settings_entries(settings), cx).with_style(ListStyle::actions()));
        let (this, shown) = (cx.weak_entity(), cx.weak_entity());
        let toggles = jolt_ui::keep_popup::Toggles::new(
            move |id, cx| drop(this.update(cx, |this, cx| this.toggle_setting(&id, cx))),
            move |cx| shown.read_with(cx, |this, _| settings_entries(this.shared.borrow().model.settings())).ok(),
        );
        list.update(cx, |list, _| list.set_toggles(toggles));
        let list_size = list.read(cx).size_for_window(window, cx);
        let bounds = window.bounds();
        let toolbar_x = f32::from(bounds.size.width) - SEARCH_RIGHT - (TOOLBAR_LEFT + 2. * jolt_ui::action_toolbar::BUTTON_WIDTH);
        let button_x = toolbar_x + TOOLBAR_LEFT + jolt_ui::action_toolbar::BUTTON_WIDTH;
        let button_bottom = DRAG_AREA_HEIGHT
            + 2. * DRAG_AREA_BORDER
            + ((search_field::height(cx) - jolt_ui::action_toolbar::BUTTON_HEIGHT) / 2.).floor()
            + jolt_ui::action_toolbar::BUTTON_HEIGHT;
        let origin = bounds.origin + point(px(button_x + 2.), px(button_bottom));
        let origin = jolt_ui::popup_window::fitted(origin, list_size, window, cx);
        let options = gpui::WindowOptions {
            window_bounds: Some(gpui::WindowBounds::Windowed(Bounds::new(origin, size(px(list_size.width), px(list_size.height))))),
            titlebar: None,
            focus: true,
            kind: jolt_ui::popup_window::kind(window),
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            window_background: gpui::WindowBackgroundAppearance::Transparent,
            ..Default::default()
        };
        cx.subscribe(&list, |this, _, event: &ListPopupEvent, cx| {
            if let ListPopupEvent::Chosen(id) = event {
                this.toggle_setting(id, cx);
            }
            this.close_settings(cx);
        })
        .detach();
        let root = list.clone();
        let this = cx.weak_entity();
        let task = cx.open_window(options, move |window, cx| {
            // A heavyweight popup (`AbstractPopup.show`), showing the default border.
            let border = jolt_ui::popup_window::default_border(cx);
            jolt_ui::popup_window::configure(window, jolt_ui::popup_window::PopupCornerType::RoundedWindow, Some(border), cx);
            root.update(cx, |_, cx| {
                cx.observe_window_activation(window, move |_, window, cx| {
                    if !window.is_window_active() {
                        this.update(cx, |this, cx| this.close_settings(cx)).ok();
                    }
                })
                .detach();
            });
            let focus = root.focus_handle(cx);
            window.focus(&focus, cx);
            root
        });
        let this = cx.weak_entity();
        cx.spawn(async move |_, cx| {
            let Ok(handle) = task.await else { return };
            this.update(cx, |popup, _| popup.settings_menu = Some(handle)).ok();
        })
        .detach();
    }

    fn close_settings(&mut self, cx: &mut Context<Self>) {
        if let Some(handle) = self.settings_menu.take() {
            cx.defer(move |cx| {
                handle.update(cx, |_, window, _| window.remove_window()).ok();
            });
        }
        if let Some(window) = self.window {
            let tree = self.tree.clone();
            cx.defer(move |cx| {
                window
                    .update(cx, |_, window, cx| {
                        window.activate_window();
                        window.focus(&tree.focus_handle(cx), cx);
                    })
                    .ok();
            });
        }
    }

    /// `GitBranchesPopupSettingsToggleAction.changeSetting`.
    fn toggle_setting(&mut self, id: &str, cx: &mut Context<Self>) {
        let mut settings = self.shared.borrow().model.settings();
        match id {
            "git.branches.popup.filter.by.action" => settings.filter_actions = !settings.filter_actions,
            "git.branches.group.by.directory" => settings.grouping = !settings.grouping,
            "git.branches.show.recent" => settings.show_recent = !settings.show_recent,
            "git.branches.show.tags" => settings.show_tags = !settings.show_tags,
            _ => return,
        }
        settings.save(self.repository.root());
        let built = {
            let mut shared = self.shared.borrow_mut();
            shared.model.apply(settings);
            shared.model.build(shared.matcher.as_ref(), cx)
        };
        self.show_built(built, cx);
        cx.notify();
    }

    /// `GitBranchPopupFetchAction`: the fetch, unless one runs; the popup stays open.
    fn fetch(&mut self, cx: &mut Context<Self>) {
        if self.fetching {
            return;
        }
        self.run_action("Git.Fetch".into(), cx);
    }

    /// `toggleFavorite`: the ref marked or unmarked, the tree sorted again.
    fn toggle_favorite(&mut self, ty: RefType, name: &str, cx: &mut Context<Self>) {
        toggle_favorite(ty.kind(), name, cx);
        self.rebuild_keeping_state(cx);
    }
}

impl Render for BranchesPopup {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let background = theme.color_chain(&["Popup.background", "List.background"], 0x26282C);
        // The border on the window in a dark theme, else the content's (`popup_window`).
        let border = jolt_ui::popup_window::default_content_border(cx);
        let placeholder = "Search for branches and actions";
        let toolbar = ActionToolbar::new("branches-popup-toolbar")
            .insets_x(TOOLBAR_LEFT, 0.)
            .height(search_field::height(cx))
            .button(
                ActionButton::new("branches-fetch", "expui/vcs/fetch.svg")
                    .action("Git.Fetch", None)
                    // `GitFetch.update`: disabled without remotes or while a fetch runs.
                    .disabled(!self.shared.borrow().model.refs.has_remotes || self.fetching)
                    .on_click(cx.listener(|this, _, _, cx| this.fetch(cx))),
            )
            .button(
                ActionButton::new("branches-settings", "expui/general/settings.svg")
                    // `GitBranchesTreePopupSettings`.
                    .help(jolt_ui::help_tooltip::HelpTooltip::new(
                        jolt_ui::popup_menu::ActionTexts::message(
                            "messages.DvcsBundle",
                            "action.BranchActionGroupPopup.settings.text",
                            &[],
                            cx,
                        )
                        .unwrap_or_default(),
                    ))
                    .on_click(cx.listener(|this, _, window, cx| this.show_settings(window, cx))),
            );
        let toolbar_width = toolbar.preferred_width(cx.theme());
        div()
            .track_focus(&self.focus_handle)
            .key_context("BranchesPopup")
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                // The search field keeps its own keys, but Up, Down, Enter and Escape.
                let search_focused = this.search.focus_handle(cx).is_focused(window);
                if this.shortcut(&event.keystroke, window, cx) {
                    cx.stop_propagation();
                } else if !search_focused || matches!(event.keystroke.key.as_str(), "up" | "down" | "enter" | "escape") {
                    this.key_down(event, window, cx);
                }
            }))
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(background)
            .font(jolt_ui::fonts::ui_font(&theme.ui_font_family))
            .text_size(theme.ui_font_size)
            // The drag area (`WindowMoveListener`).
            .child(
                div()
                    .flex_none()
                    .h(px(DRAG_AREA_HEIGHT + 2. * DRAG_AREA_BORDER))
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move()),
            )
            .child(
                div()
                    .flex_none()
                    .h(px(search_field::height(cx)))
                    .flex()
                    .pl(px(SEARCH_LEFT))
                    .pr(px(SEARCH_RIGHT))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(SearchFieldWithExtension::new(placeholder).editor(self.search.clone()).background(background)),
                    )
                    .child(div().flex_none().w(px(toolbar_width)).h_full().child(toolbar)),
            )
            .child(div().flex_1().min_h_0().child(self.tree.clone()))
            // `PopupBorder`: a rectangle a pixel wide inside the content, over it.
            .children(border.map(|border| div().absolute().inset_0().border_1().border_color(border)))
            .child(resize_zones(&self.mouse, gpui::size(MIN_WIDTH, MIN_HEIGHT)))
    }
}

/// The actions that aren't `GitSingleRefAction`s, which `GitTrackedBranchActionGroup` doesn't
/// wrap: in the tracked branch's step they act on the local branch still.
const UNWRAPPED_ACTIONS: &[&str] = &["Git.Checkout.Update", "Git.CreateNewWorkingTree"];

/// A branch's actions (`Git.Branch`), each presented for the ref as its `update` does, the ones
/// Jolt hasn't ported disabled; `selected` is the ref the popup selected (`SELECTED_REF_DATA_KEY`),
/// which the unwrapped actions see.
fn branch_menu(ty: RefType, name: &str, selected: (RefType, &str), refs: &RefsState, cx: &App) -> Vec<ListEntry> {
    let (selected_local, selected_name) = (selected.0.kind() == RefKind::LocalBranch, selected.1);
    let selected_current = refs.is_current(selected.0.kind(), selected_name);
    let kind = ty.kind();
    let (local, remote, branch) = (kind == RefKind::LocalBranch, kind == RefKind::RemoteBranch, kind != RefKind::Tag);
    let current = refs.is_current(kind, name);
    let detached = refs.current.is_none();
    // `getCurrentBranchTruncatedPresentation`: the current branch, or HEAD's hash.
    let current_name = refs.current.clone().or_else(|| refs.head.clone()).unwrap_or_default();
    let (x, cur) = (quoted(name), quoted(&current_name));
    let update = |item: &mut MenuItem| -> bool {
        item.set_enabled(true);
        match item.id.as_ref() {
            "GitCheckoutAction" => {
                item.text = "Checkout".into();
                !current
            }
            // `GitOpenExistingWorkingTreeForLocalBranchAction`.
            OPEN_WORKTREE => {
                item.text = "Open Worktree\u{2026}".into();
                local && refs.elsewhere.contains_key(name)
            }
            "GitCheckoutAsNewBranch" => {
                item.text = format!("New Branch from {x}\u{2026}").into();
                branch
            }
            "GitCheckoutWithRebaseAction" => {
                item.text = format!("Checkout and Rebase onto {cur}").into();
                branch && !current
            }
            // `GitCheckoutWithUpdateAction`: disabled without a tracked branch, and hidden without any remote one.
            "Git.Checkout.Update" => {
                item.text = "Checkout and Update".into();
                item.set_enabled(refs.upstreams.contains_key(selected_name));
                selected_local && !selected_current && !refs.remotes.is_empty()
            }
            "Git.Ref.Compare.With" => {
                item.text = format!("Compare with {cur}").into();
                // Not ported: shown disabled with the unported mark.
                item.enabled = false;
                item.unported = true;
                !current
            }
            "Git.Ref.Diff.With.Local" => {
                item.text = "Show Diff with Working Tree".into();
                true
            }
            "GitRebaseBranchAction" => {
                item.text = format!("Rebase {cur} onto {x}").into();
                item.set_enabled(!detached);
                branch && !current
            }
            "GitMergeRefAction" => {
                item.text = format!("Merge {x} into {cur}").into();
                !current
            }
            "Git.CreateNewWorkingTree" => {
                // `GitCreateWorkingTreeAction` doesn't shorten the name.
                item.text = format!("New Worktree from '{selected_name}'\u{2026}").into();
                true
            }
            // `GitUpdateSelectedBranchAction`: disabled without a tracked branch.
            "GitUpdateSelectedBranchAction" => {
                item.text = "Update".into();
                item.set_enabled(refs.upstreams.contains_key(name));
                local && refs.has_remotes
            }
            "GitPushBranchAction" => {
                item.text = "Push\u{2026}".into();
                local
            }
            "GitPullBranchAction$WithRebase" => {
                item.text = format!("Pull into {cur} Using Rebase").into();
                remote
            }
            "GitPullBranchAction$WithMerge" => {
                item.text = format!("Pull into {cur} Using Merge").into();
                remote
            }
            "Git.Rename.Local.Branch" => {
                item.text = "Rename\u{2026}".into();
                local
            }
            // Unless it is a protected remote branch (`isRemoteBranchProtected`).
            "GitDeleteRefAction" => {
                item.text = "Delete".into();
                let protected = remote && {
                    let short = name.split_once('/').map_or(name, |(_, branch)| branch);
                    crate::push_dialog::is_branch_protected(short, &crate::update_process::git_options(cx).protected_branches)
                };
                item.set_enabled(!protected);
                !current
            }
            // `GitTrackedBranchActionGroup`: the tracked branch's own actions, a step further; its
            // children come when it opens, so the empty group stays.
            TRACKED_BRANCH => {
                let Some(tracked) = refs.upstreams.get(name).filter(|_| local) else { return false };
                item.text = format!("Tracked Branch '{tracked}'").into();
                item.submenu = None;
                true
            }
            _ => false,
        }
    };
    let mut entries = jolt_ui::list_popup::from_menu(present(ActionGroups::entries(BRANCH_ACTIONS, cx), &update));
    for entry in &mut entries {
        if let ListEntry::Item(item) = entry {
            item.icon = None;
            item.submenu = item.id.as_ref() == TRACKED_BRANCH;
        }
    }
    entries
}

/// Opens the project in the worktree that has the branch checked out.
const OPEN_WORKTREE: &str = "GitOpenExistingWorkingTreeForLocalBranchAction";

/// The tracked branch's group in a branch's actions (`Git.Branch.Tracked`).
const TRACKED_BRANCH: &str = "Git.Branch.Tracked";

/// `GitBranchesTreeIconProvider.forRef`: the empty star on the selected ref that isn't a
/// favorite (clicking it marks it), then the current branch's tag, the star, a tag's label, or
/// the branch icon.
pub(crate) fn ref_icon(kind: RefKind, name: &str, refs: &RefsState, selected: bool, cx: &App) -> &'static str {
    let (current, favorite) = (refs.is_current(kind, name), is_favorite(kind, name, cx));
    match () {
        _ if selected && !favorite => "expui/nodes/starEmpty.svg",
        _ if current && favorite => "new/currentBranchFavoriteLabel.svg",
        _ if current => "new/currentBranchLabel.svg",
        _ if favorite => "expui/nodes/star.svg",
        _ if kind == RefKind::Tag => "new/branchLabel.svg",
        _ => "expui/general/vcs.svg",
    }
}

/// What a row shows, from left to right (`GitDefaultBranchesTreeRenderer.configureTreeCellComponent`).
struct RowContent {
    /// The main icon, of all but actions and groups.
    icon: Option<&'static str>,
    text: String,
    is_disabled: bool,
    /// The commits to come in and to go out.
    counters: Option<(usize, usize)>,
    /// The local branch's tracked branch, or the action's shortcut.
    secondary: Option<String>,
    /// Whether it opens a list of actions.
    has_arrow: bool,
}

impl RowContent {
    /// None for a separator, which the tree draws.
    fn new(node: &Node, model: &Model, selected: bool, cx: &App) -> Option<Self> {
        let plain = |icon, text| Self { icon, text, is_disabled: false, counters: None, secondary: None, has_arrow: false };
        Some(match node {
            Node::Action(id) => {
                let action = model.action(id)?;
                let secondary = action.shortcut.as_ref().map(ToString::to_string);
                Self { is_disabled: !action.enabled, secondary, ..plain(None, action.text.to_string()) }
            }
            Node::Group(ty) => plain(None, ty.text().to_owned()),
            Node::Folder(_, path) => plain(Some("expui/nodes/folder.svg"), path.last().cloned().unwrap_or_default()),
            Node::Ref(ty, name) => {
                let kind = ty.kind();
                let text = if model.grouping { name.rsplit('/').next().unwrap_or(name) } else { name };
                let local = kind == RefKind::LocalBranch;
                Self {
                    counters: local.then(|| model.refs.in_out.get(name).copied()).flatten(),
                    secondary: local.then(|| model.refs.upstreams.get(name).cloned()).flatten(),
                    has_arrow: true,
                    ..plain(Some(ref_icon(kind, name, &model.refs, selected, cx)), text.to_owned())
                }
            }
            Node::Worktrees => plain(None, "Worktrees".to_owned()),
            Node::Worktree(root) => {
                let folder = model.folders.iter().find(|folder| folder.root == *root)?;
                let icon = if *root == model.here { "new/currentBranchLabel.svg" } else { crate::project_sidebar::BRANCH };
                let secondary = folder.is_main.then(|| "main folder".to_owned());
                Self { secondary, ..plain(Some(icon), folder.name.to_string()) }
            }
            Node::MoreWorktrees => {
                let (_, more) = model.matched_folders(None);
                plain(Some("expui/general/chevronDown.svg"), crate::project_sidebar::more_text(more).to_string())
            }
            Node::Separator(_) => return None,
        })
    }

    /// The secondary text's right border.
    fn secondary_right(&self) -> f32 {
        if self.has_arrow { 0. } else { SELECTION_INNER_RIGHT }
    }

    /// The row's preferred width: its parts side by side.
    fn width(&self, window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let icon = self.icon.map_or(0., |_| ICON_SIZE as f32 + MAIN_ICON_GAP);
        let text = ColoredCell::new(0.).append(Fragment::new(self.text.clone(), gpui::black())).preferred_width(window, cx);
        let counters = self
            .counters
            .map_or(0., |(incoming, outgoing)| counters(incoming, outgoing).iter().map(|counter| counter.width(window, cx)).sum::<f32>());
        let secondary = self.secondary.as_ref().map_or(0., |text| f32::from(java_string_width(text, &font, theme.ui_font_size, window)));
        let arrow = if self.has_arrow { ARROW_GAP + ICON_SIZE as f32 } else { 0. };
        icon + text + counters + SECONDARY_GAP + secondary + self.secondary_right() + arrow + CELL_RIGHT
    }
}

/// `GitBranchesTreeRendererClipper`: a ref's name in a text component that has `room` for it. The characters' widths are rounded, so
/// a long name can lose its end where all of it fits.
fn clipped_name(name: &str, room: f32, char_width: impl Fn(char) -> f32) -> String {
    // `getAvailTextLength`.
    let (mut width, mut fitting) = (0., 0_usize);
    for c in name.chars() {
        if width >= room {
            fitting = fitting.saturating_sub(1);
            break;
        }
        fitting += 1;
        width += char_width(c);
    }
    // `GitBranchPresentation.truncateBranchName`, with no suffix and no delta.
    let count = name.chars().count();
    if count <= fitting || fitting < 2 { name.to_owned() } else { name.chars().take(fitting - 2).chain(['…']).collect() }
}

/// `GitDefaultBranchesTreeRenderer.getTreeCellRendererComponent`: the row's icon and text, the
/// local branch's counters and tracked branch or the action's shortcut, and the arrow of a ref.
fn render_row(shared: &Shared, row: &TreeRow<Node>, state: CellState, window: &mut Window, cx: &mut App) -> AnyElement {
    let Some(content) = RowContent::new(&row.id, &shared.model, state.selected, cx) else { return div().into_any_element() };
    let theme = cx.theme();
    let foreground = if state.selected {
        theme.color_chain(&["Tree.selectionForeground", "Tree.foreground"], 0xD1D3D9)
    } else {
        jolt_ui::current_theme::tree::foreground(theme)
    };
    let inactive = theme.color_or("Component.infoForeground", 0x73767C);
    // The tracked branch's and the shortcuts'.
    let secondary_color = if state.selected { foreground } else { jolt_ui::color_util::gray() };
    let secondary_right = content.secondary_right();
    let RowContent { icon: main_icon, text, is_disabled: disabled, counters, secondary, has_arrow: arrow } = content;
    let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
    let height = state.row_height;
    let is_ref = matches!(row.id, Node::Ref(..));
    // The text, its matches highlighted (`SpeedSearchUtil.applySpeedSearchHighlightingFiltered`).
    let color = if disabled { inactive } else { foreground };
    let fragments = match &shared.matcher {
        Some(matcher) if !disabled => highlighted(&text, &matcher.fragments(&text), color),
        _ => vec![Fragment::new(text.clone(), color)],
    };
    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
    // `GridBagLayout` centers each cell's component in the row, halving the room left as an
    // integer: the icon and text panel as tall as the text component
    // (`SimpleColoredComponent.computePreferredHeight`: its ipad (1, 1), its own border
    // (`empty(1)`) and at least 16 for the text), the tracked branch's label as its font.
    let row_height = height as i32;
    let text_border = jolt_ui::colored_text::TEXT_BORDER as i32;
    let panel_height = ICON_SIZE.max(2 + 2 * text_border + metrics.height.max(MIN_TEXT_HEIGHT));
    let panel_top = ((row_height - panel_height) / 2) as f32;
    let icon_top = panel_top + ((panel_height - ICON_SIZE) / 2) as f32;
    let label_y = (row_height - metrics.height) / 2;
    let label_top = metrics.top_for_baseline(metrics.label_baseline(label_y, metrics.height));
    let whole = ColoredCell::new(panel_height as f32).append_all(fragments.clone());
    let text_width = whole.preferred_width(window, cx);
    let cell = if is_ref && fragments.len() == 1 {
        let char_width = |c: char| f32::from(java_string_width(c.encode_utf8(&mut [0; 4]), &font, theme.ui_font_size, window));
        let clipped = clipped_name(&text, text_width - ColoredCell::text_x(false), char_width);
        // It may be a match as a whole.
        ColoredCell::new(panel_height as f32).append(Fragment { text: clipped.into(), ..fragments[0].clone() })
    } else {
        whole
    };
    let counters: Vec<_> = counters.into_iter().flat_map(|(incoming, outgoing)| self::counters(incoming, outgoing)).collect();
    let counters: Vec<_> = counters.into_iter().map(|counter| counter.render(height, window, cx)).collect();
    div()
        .relative()
        .size_full()
        .flex()
        .items_center()
        .pr(px(CELL_RIGHT))
        .child(
            // Clipped: what doesn't fit is cut before the arrow.
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .h_full()
                .flex()
                .items_center()
                .when_some(main_icon, |panel, path| {
                    // `isMainIconAt`: a click on a ref's icon label toggles its favorite
                    // (`handleIconClick`) rather than opening its actions.
                    let favorite_toggle = match (&row.id, shared.popup.clone()) {
                        (Node::Ref(ty, name), Some(popup)) => Some((*ty, name.clone(), popup)),
                        _ => None,
                    };
                    panel.child(
                        div()
                            .relative()
                            .flex_none()
                            .w(px(ICON_SIZE as f32 + MAIN_ICON_GAP))
                            .h_full()
                            .child(div().absolute().top(px(icon_top)).child(icon(path)))
                            .when_some(favorite_toggle, |label, (ty, name, popup)| {
                                label.on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                    cx.stop_propagation();
                                    popup.update(cx, |popup, cx| popup.toggle_favorite(ty, &name, cx)).ok();
                                })
                            }),
                    )
                })
                .child(
                    div()
                        .relative()
                        .flex_shrink_0()
                        .min_w_0()
                        .overflow_hidden()
                        .w(px(text_width))
                        .h_full()
                        .child(div().absolute().top(px(panel_top)).w_full().h(px(panel_height as f32)).child(cell)),
                )
                .children(counters)
                .child(div().relative().flex_1().min_w_0().h_full().pl(px(SECONDARY_GAP)).pr(px(secondary_right)).when_some(
                    secondary,
                    |label, secondary| {
                        label.child(
                            div()
                                .absolute()
                                .right(px(secondary_right))
                                .top(label_top)
                                .line_height(metrics.line_height())
                                .whitespace_nowrap()
                                .text_color(if disabled { inactive } else { secondary_color })
                                .font(font.clone())
                                .child(secondary),
                        )
                    },
                )),
        )
        .when(arrow, |row| {
            row.child(div().flex_none().pl(px(ARROW_GAP)).h_full().flex().items_center().child(icon("expui/general/chevronRight.svg")))
        })
        .into_any_element()
}

/// The text with its matched ranges (by characters) on the search match's background.
pub(crate) fn highlighted(text: &str, ranges: &[std::ops::Range<usize>], color: Hsla) -> Vec<Fragment> {
    if ranges.is_empty() {
        return vec![Fragment::new(text.to_owned(), color)];
    }
    let chars: Vec<char> = text.chars().collect();
    let mut fragments = Vec::new();
    let mut at = 0;
    for range in ranges {
        let (start, end) = (range.start.min(chars.len()), range.end.min(chars.len()));
        if start > at {
            fragments.push(Fragment::new(chars[at..start].iter().collect::<String>(), color));
        }
        if end > start {
            fragments.push(Fragment::new(chars[start..end].iter().collect::<String>(), color).search_match(true));
        }
        at = end.max(at);
    }
    if at < chars.len() {
        fragments.push(Fragment::new(chars[at..].iter().collect::<String>(), color));
    }
    fragments
}

/// A label of `GitIncomingOutgoingUi`: an icon and a number in the small font.
struct Counter {
    text: String,
    icon: &'static str,
    color: u32,
    /// Its border at the left and the right; there is 1 at the top.
    borders: (f32, f32),
}

/// The commits to come in and to go out, without those of which there are none.
fn counters(incoming: usize, outgoing: usize) -> Vec<Counter> {
    // `shrinkTo99`.
    let text = |count: usize| if count > 99 { "99+".to_owned() } else { count.to_string() };
    let incoming = (incoming > 0).then(|| Counter {
        text: text(incoming),
        icon: "new/changesUpdate@12x12.svg",
        color: INCOMING_FOREGROUND,
        borders: (10., 1.),
    });
    let outgoing = (outgoing > 0).then(|| Counter {
        text: text(outgoing),
        icon: "new/changesPush@12x12.svg",
        color: OUTGOING_FOREGROUND,
        borders: (2., 10.),
    });
    incoming.into_iter().chain(outgoing).collect()
}

impl Counter {
    /// `UIUtil.getFontSize(SMALL)`.
    fn font_size(theme: &jolt_ui::Theme) -> gpui::Pixels {
        px(f32::from(jolt_ui::fonts::small_font_size(theme.ui_font_size)))
    }

    fn width(&self, window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let text = f32::from(java_string_width(&self.text, &font, Self::font_size(theme), window));
        self.borders.0 + COUNTER_ICON + COUNTER_ICON_GAP + text + self.borders.1
    }

    fn render(self, height: f32, window: &Window, cx: &App) -> gpui::Div {
        let theme = cx.theme();
        let size = Self::font_size(theme);
        let metrics = FontMetrics::new(&theme.ui_font_family, size, gpui::FontWeight::NORMAL, cx);
        // The label is centered in the row with its top border (1); its icon and text are
        // centered in what is left.
        let inner = (COUNTER_ICON as i32).max(metrics.height);
        let top = ((height as i32 - (inner + 1)) / 2 + 1) as f32;
        let icon_top = top + ((inner - COUNTER_ICON as i32) / 2) as f32;
        let baseline = metrics.label_baseline(top as i32, inner);
        let left = self.borders.0;
        div()
            .flex_none()
            .relative()
            .h_full()
            .w(px(self.width(window, cx)))
            .child(div().absolute().left(px(left)).top(px(icon_top)).child(icon(self.icon).size(px(COUNTER_ICON))))
            .child(
                div()
                    .absolute()
                    .left(px(left + COUNTER_ICON + COUNTER_ICON_GAP))
                    .top(metrics.top_for_baseline(baseline))
                    .line_height(metrics.line_height())
                    .text_size(size)
                    .whitespace_nowrap()
                    .text_color(gpui::rgb(self.color))
                    .child(self.text),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_loses_its_end_by_the_rounded_widths_of_its_characters() {
        // Twenty characters of 6.6, which count as 7: those that start before the end fit.
        assert_eq!(clipped_name("abcdefghijklmnopqrst", 134., |_| 7.), "abcdefghijklmnopqrst");
        // One is left out for one that doesn't fit, and one for the dots.
        assert_eq!(clipped_name("abcdefghijklmnopqrst", 133., |_| 7.), "abcdefghijklmnop\u{2026}");
        assert_eq!(clipped_name("ab", 0., |_| 7.), "ab");
    }

    #[test]
    fn keeps_groups_and_the_folders_right_in_them() {
        let folder = |parts: &[&str]| Node::Folder(RefType::Remote, parts.iter().map(|part| part.to_string()).collect());
        assert_eq!(kept_path(&Node::Group(RefType::Remote)), Some(vec!["Remote"]));
        assert_eq!(kept_path(&folder(&["origin"])), Some(vec!["Remote", "origin"]));
        assert_eq!(kept_path(&folder(&["origin", "feature"])), None);
        assert_eq!(kept_path(&Node::Ref(RefType::Remote, "origin/main".into())), None);
    }

    #[test]
    fn truncates_long_branch_names() {
        assert_eq!(truncate_branch_name("feature/short"), "feature/short");
        let long = "feature/a-very-long-branch-name-that-goes-on-and-on";
        let truncated = truncate_branch_name(long);
        assert_eq!(truncated.chars().count(), 39);
        assert!(truncated.ends_with("d-on"));
        assert!(truncated.contains('\u{2026}'));
    }

    #[gpui::test]
    fn worktrees_come_before_the_branches(cx: &mut gpui::TestAppContext) {
        let folder = |name: &str| Folder { root: name.into(), name: format!("fix/{name}").into(), is_main: name == "app" };
        let mut model = Model {
            actions: Vec::new(),
            refs: RefsState { current: Some("fix/app".into()), locals: vec!["fix/app".into(), "fix/d".into()], ..Default::default() },
            here: "app".into(),
            folders: ["app", "a", "b", "c", "d", "e", "f", "g"].map(folder).into(),
            shows_all_folders: false,
            filter_actions: true,
            grouping: true,
            show_recent: true,
            show_tags: true,
        };
        let built = |model: &Model, pattern: &str| cx.read(|cx| model.build(Matcher::new(pattern).as_ref(), cx));
        let shown = |built: &Built| built.roots[0].children.iter().map(|node| node.id.clone()).collect::<Vec<_>>();
        let all = ["app", "a", "b", "c", "d", "e", "f", "g"].map(|name| Node::Worktree(name.into()));
        let first = built(&model, "");
        assert_eq!(first.roots.iter().map(|root| &root.id).collect::<Vec<_>>(), [&Node::Worktrees, &Node::Group(RefType::Local)]);
        assert_eq!(shown(&first), [&all[..6], &[Node::MoreWorktrees]].concat());
        assert_eq!(first.preferred, Some(Node::Ref(RefType::Local, "fix/app".into())));
        assert!(first.expand.contains(&Node::Worktrees));
        // The branch that is elsewhere is gone to, and shows below too.
        let found = built(&model, "d");
        assert_eq!((shown(&found), &found.preferred), (vec![all[4].clone()], &Some(all[4].clone())));
        assert!(found.expand.contains(&Node::Folder(RefType::Local, vec!["fix".into()])));
        // Not the folder that this is.
        assert_eq!(built(&model, "app").preferred, Some(Node::Ref(RefType::Local, "fix/app".into())));
        model.shows_all_folders = true;
        assert_eq!(shown(&built(&model, "")), all);
        model.folders.clear();
        assert_eq!(built(&model, "").roots.len(), 1);
    }

    #[test]
    fn builds_folders_in_order() {
        let level = ["origin/main", "origin/feature/x", "other"]
            .iter()
            .map(|name| (name.split('/').map(str::to_owned).collect(), name.to_string()))
            .collect();
        let tree = build_subtree(level);
        assert_eq!(tree.iter().map(|(key, _)| key.as_str()).collect::<Vec<_>>(), ["origin", "other"]);
        let Subtree::Folder(origin) = &tree[0].1 else { panic!("origin is a folder") };
        assert_eq!(origin.iter().map(|(key, _)| key.as_str()).collect::<Vec<_>>(), ["main", "feature"]);
    }
}

/// Runs a ref's action (`Git.Branch`), from the branches popup or the log's branches tree.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_ref_action(
    repository: Repository,
    refs: &RefsState,
    workbench: WeakEntity<Workbench>,
    owner: AnyWindowHandle,
    id: &str,
    kind: RefKind,
    name: &str,
    cx: &mut App,
) {
    let current = refs.current.clone().unwrap_or_default();
    let action = match id {
        "GitCheckoutAction" if kind == RefKind::RemoteBranch => Some(BranchAction::CheckoutRemote(name.to_owned())),
        "GitCheckoutAction" => Some(BranchAction::Checkout(name.to_owned())),
        "GitCheckoutWithRebaseAction" => Some(BranchAction::CheckoutAndRebase { branch: name.to_owned(), current }),
        "GitRebaseBranchAction" => Some(BranchAction::RebaseOnto { current, onto: name.to_owned() }),
        "GitMergeRefAction" => Some(BranchAction::Merge { branch: name.to_owned(), current }),
        "GitDeleteRefAction" if kind == RefKind::LocalBranch => Some(BranchAction::Delete(name.to_owned())),
        "Git.Checkout.Update" => Some(BranchAction::CheckoutAndUpdate(name.to_owned())),
        OPEN_WORKTREE => {
            if let Some(folder) = refs.elsewhere.get(name).cloned() {
                cx.defer(move |cx| crate::open_or_activate(folder, cx));
            }
            return;
        }
        "Git.CreateNewWorkingTree" => {
            let from = Some((kind, name.to_owned()));
            let root = workbench.upgrade().map(|workbench| workbench.read(cx).root().to_owned());
            crate::worktree_operations::new_worktree(root.unwrap_or_else(|| repository.root().to_owned()), from, cx);
            return;
        }
        // `updateBranches`: the current branch by the update process, another by a fetch.
        "GitUpdateSelectedBranchAction" if refs.is_current(kind, name) => {
            let (repository, workbench) = (repository.clone(), workbench.clone());
            let method = crate::update_process::UpdateMethod::saved(cx);
            crate::workbench::run_update(repository, method, workbench, cx);
            return;
        }
        "GitUpdateSelectedBranchAction" => refs.upstreams.get(name).and_then(|upstream| {
            let (remote, remote_branch) = upstream.split_once('/')?;
            Some(BranchAction::UpdateBranch { branch: name.to_owned(), remote: remote.to_owned(), remote_branch: remote_branch.to_owned() })
        }),
        // `GitShowDiffWithRefAction`, for the current branch by its name (`GitBranchUtil.getBranchNameOrRev`).
        "Git.Ref.Diff.With.Local" => {
            let checked_out = refs.current.clone().or_else(|| refs.head.clone()).unwrap_or_default();
            let of = Compared::Branch { revision: full_name(kind, name), name: name.to_owned(), checked_out };
            let comparison = Comparison { repository, of };
            cx.defer(move |cx| _ = workbench.update(cx, |workbench, cx| workbench.show_comparison(comparison, cx)));
            return;
        }
        "GitDeleteRefAction" if kind == RefKind::Tag => {
            branch_actions::delete_tag(repository, name.to_owned(), workbench, cx);
            return;
        }
        "GitDeleteRefAction" if kind == RefKind::RemoteBranch => {
            let (repository, branch, workbench) = (repository.clone(), name.to_owned(), workbench.clone());
            cx.update_window(owner, move |_, window, cx| branch_actions::delete_remote(repository, branch, window, workbench, cx)).ok();
            return;
        }
        _ => None,
    };
    let (repository, workbench, owner) = (repository.clone(), workbench.clone(), owner);
    if let Some(action) = action {
        branch_actions::run(repository, action, owner, workbench, cx);
        return;
    }
    let (id, name) = (id.to_owned(), name.to_owned());
    let upstream = refs.upstreams.get(&name).cloned();
    cx.update_window(owner, move |_, window, cx| {
        workbench
            .update(cx, |this, cx| match id.as_str() {
                // `GitCheckoutAsNewBranch`: from the ref's commit, named as the branch (a
                // remote one's without its remote).
                "GitCheckoutAsNewBranch" => {
                    let initial = if kind == RefKind::RemoteBranch {
                        name.split_once('/').map_or(name.clone(), |(_, branch)| branch.to_owned())
                    } else {
                        name.clone()
                    };
                    this.new_branch_from(repository, format!("{name}^0"), format!("Create Branch from {name}").into(), initial, window, cx)
                }
                "GitPushBranchAction" => this.push_branch(Some(crate::push_dialog::PushSource::Branch(name.clone())), window, cx),
                "Git.Rename.Local.Branch" => this.rename_branch(repository, name.clone(), upstream.is_some(), window, cx),
                // `GitPullBranchAction`: the remote branch into the current one.
                "GitPullBranchAction$WithRebase" | "GitPullBranchAction$WithMerge" => {
                    let Some((remote, branch)) = name.split_once('/') else { return };
                    let options = if id.ends_with("WithRebase") { vec![crate::pull_dialog::PullOption::Rebase] } else { Vec::new() };
                    let request = crate::pull_dialog::PullRequest { remote: remote.to_owned(), branch: branch.to_owned(), options };
                    crate::workbench::run_pull(repository, request, cx.weak_entity(), cx);
                }
                _ => log::info!("branch action {id} is not ported yet"),
            })
            .ok();
    })
    .ok();
}

fn full_name(kind: RefKind, name: &str) -> String {
    let folder = match kind {
        RefKind::LocalBranch => "heads",
        RefKind::RemoteBranch => "remotes",
        RefKind::Tag => "tags",
    };
    format!("refs/{folder}/{name}")
}

/// The id that a menu gives to `action` for a ref, as it may have the same action for several of them.
pub(crate) fn ref_action_id(action: &str, kind: RefKind, name: &str) -> SharedString {
    format!("{action} {}", full_name(kind, name)).into()
}

/// The action of such an id, and its ref.
pub(crate) fn parse_ref_action(id: &str) -> Option<(&str, RefKind, &str)> {
    let (action, full) = id.split_once(' ')?;
    let (folder, name) = full.strip_prefix("refs/")?.split_once('/')?;
    let kind = match folder {
        "heads" => RefKind::LocalBranch,
        "remotes" => RefKind::RemoteBranch,
        "tags" => RefKind::Tag,
        _ => return None,
    };
    Some((action, kind, name))
}

/// A ref's actions (`Git.Branch`) as a popup menu, as the branches popup presents them for it. Their ids are those of
/// `ref_action_id`.
pub(crate) fn ref_menu(kind: RefKind, name: &str, refs: &RefsState, cx: &App) -> Vec<MenuEntry> {
    let ty = match kind {
        RefKind::LocalBranch => RefType::Local,
        RefKind::RemoteBranch => RefType::Remote,
        RefKind::Tag => RefType::Tags,
    };
    let entries = branch_menu(ty, name, (ty, name), refs, cx);
    menu_of(entries, kind, name, &|| {
        let tracked = refs.upstreams.get(name)?;
        let entries = branch_menu(RefType::Remote, tracked, (ty, name), refs, cx);
        Some(menu_of(entries, RefKind::RemoteBranch, tracked, &|| None))
    })
}

/// The entries as those of a popup menu about a ref; `tracked` gives those about the branch it tracks.
fn menu_of(entries: Vec<ListEntry>, kind: RefKind, name: &str, tracked: &dyn Fn() -> Option<Vec<MenuEntry>>) -> Vec<MenuEntry> {
    entries
        .into_iter()
        .map(|entry| match entry {
            ListEntry::Item(item) => MenuEntry::Item(MenuItem {
                enabled: item.enabled,
                unported: item.unported,
                submenu: item.submenu.then(tracked).flatten(),
                shortcut: item.shortcut,
                ..MenuItem::new(ref_action_id(&item.id, kind, name), item.text)
            }),
            ListEntry::Separator => MenuEntry::Separator,
            ListEntry::Header(text) => MenuEntry::Header(text),
        })
        .collect()
}
