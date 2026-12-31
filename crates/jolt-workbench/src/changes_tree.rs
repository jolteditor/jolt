// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/ChangesTree.java
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/ChangesTreeHandlers.kt
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/ChangesTreeCellRenderer.kt
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/ChangesBrowserNodeCopyProvider.java
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/VcsTreeModelData.java
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/HoverChangesTree.kt
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/ChangesGroupingSupport.kt
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ChangesViewTreeStateStrategy.kt
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/actions/ChangesGrouppingActions.kt
// - platform/vcs-impl/shared/src/com/intellij/platform/vcs/impl/shared/commit/PartialCommitChangeNodeDecorator.kt
// - platform/vcs-impl/shared/src/com/intellij/platform/vcs/impl/shared/changes/ToggleShowIgnoredAction.kt
// - plugins/git4idea/backend/src/index/ui/GitStageTree.kt (GitStageTreeStateStrategy)

//! A tree of changed files (`ChangesTree`), as the Commit tool window, the staging area, the Rollback dialog, a commit's details
//! and the Push dialog show them: the files under their groups, with check boxes for what an operation takes where it has any, and the
//! button that chooses the groups.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, EntityId, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Point, Render, SharedString, Size, Styled as _, Window, div, point, px, size,
};
use jolt_settings::ProjectProperties;
use jolt_ui::action_toolbar::{self, ActionToolbar};
use jolt_ui::colored_text::{ColoredCell, Fragment, FragmentLink};
use jolt_ui::dialog::DialogWrapper;
use jolt_ui::icons::general;
use jolt_ui::list_popup::{ListEntry, ListItem, PopupWindow};
use jolt_ui::popup_menu::{ActionShortcuts, ContextMenu, MenuEntry};
use jolt_ui::status_text::StatusLine;
use jolt_ui::tree::{ActivateSelected, CellPainter, CellState, HoverIcon, Tree, TreeEvent, TreeLayout, TreeRow};
use jolt_ui::tree_state::TreeState;
use jolt_ui::{ActionButton, ActiveTheme as _, PerformAction};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::changes_ui::{CHECKBOX_WIDTH, inclusion_cell};
use crate::commit_files::COPY_REVISION;
use crate::context_menus::diff_items;
use crate::files;
use crate::problem_files::ProblemFiles;
use crate::stage_tree::{self, FileEntry, Grouping, Kind, Node, NodeId, Operation, Place};

/// The files an operation takes, shared by a tree and its owner.
pub(crate) type Inclusion = Rc<RefCell<Included>>;

/// The files an operation takes, by path from the repository root (`InclusionModel`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Included {
    files: HashSet<MachinePathBuf>,
    /// Those of them that it takes only a part of (`ThreeStateCheckBox.State.DONT_CARE`): how many changes they have, and how many
    /// of these it takes.
    partly: HashMap<MachinePathBuf, (usize, usize)>,
}

impl Included {
    pub fn files(&self) -> &HashSet<MachinePathBuf> {
        &self.files
    }

    pub fn partly(&self) -> impl Iterator<Item = &MachinePathBuf> {
        self.partly.keys()
    }

    pub fn contains(&self, path: &MachinePath) -> bool {
        self.files.contains(path)
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// Whether it takes all of the file, or nothing. None for a part.
    pub fn state(&self, path: &MachinePath) -> Option<bool> {
        if self.partly.contains_key(path) { None } else { Some(self.files.contains(path)) }
    }

    pub fn set(&mut self, path: &MachinePath, is_included: bool) {
        self.partly.remove(path);
        if is_included {
            self.files.insert(path.to_path_buf());
        } else {
            self.files.remove(path);
        }
    }

    pub fn set_partly(&mut self, path: &MachinePath, count: (usize, usize)) {
        self.files.insert(path.to_path_buf());
        self.partly.insert(path.to_path_buf(), count);
    }

    pub fn retain(&mut self, keeps: impl Fn(&MachinePath) -> bool) {
        self.files.retain(|path| keeps(path));
        self.partly.retain(|path, _| keeps(path));
    }
}

const DIRECTORY: &str = "directory";
const MODULE: &str = "module";
const REPOSITORY: &str = "repository";

const GROUP_BY_DIRECTORY: &str = "ChangesView.GroupBy.Directory";
const GROUP_BY_MODULE: &str = "ChangesView.GroupBy.Module";

/// Which tree it is, which decides how it keeps its state and where its settings are kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TreeKind {
    /// The Commit window's changes (`LocalChangesListView`).
    Commit,
    /// The staging area (`GitStagePanel.MyChangesTree`).
    Staging,
    /// The files that aren't under version control, in a dialog (`SpecificFilesViewDialog`).
    Files,
    /// Any other's (`ChangesTree`).
    Browser,
}

impl TreeKind {
    /// Where the project keeps the grouping keys (`installGroupingSupport`; the Commit window's are in `ChangesViewSettings`).
    fn grouping_property(self) -> &'static str {
        match self {
            TreeKind::Commit => "ChangesViewManager.groupingKeys",
            TreeKind::Staging => "GitStage.ChangesTree.GroupingKeys",
            TreeKind::Files | TreeKind::Browser => "ChangesTree.GroupingKeys",
        }
    }

    fn read_keys(self, project: &MachinePath) -> BTreeSet<String> {
        let stored = |kind: TreeKind| {
            let keys = ProjectProperties::get(project, kind.grouping_property())?;
            Some(keys.as_array()?.iter().filter_map(|key| key.as_str().map(str::to_owned)).collect())
        };
        let or_default = |keys: Option<BTreeSet<String>>| keys.unwrap_or_else(|| [DIRECTORY, MODULE, REPOSITORY].map(str::to_owned).into());
        match self {
            TreeKind::Commit => stored(self).unwrap_or_else(|| [REPOSITORY.to_owned()].into()),
            TreeKind::Files | TreeKind::Browser => or_default(stored(self)),
            // The staging area starts with the other trees' keys.
            TreeKind::Staging => stored(self).unwrap_or_else(|| {
                let mut keys = or_default(stored(TreeKind::Browser));
                keys.insert(REPOSITORY.to_owned());
                keys
            }),
        }
    }

    /// Where it is kept whether the ignored files show (`ChangesViewSettings.showIgnored`, `GitStageUiSettings.ignoredFilesShown`), and
    /// the action that changes it.
    fn ignored(self) -> Option<(&'static str, &'static str)> {
        match self {
            TreeKind::Commit => Some(("ChangesViewManager.show_ignored", "ChangesView.ShowIgnored")),
            TreeKind::Staging => Some(("Git.Stage.Ui.Settings.ignoredFilesShown", "Git.Stage.ToggleIgnored")),
            TreeKind::Files | TreeKind::Browser => None,
        }
    }

    /// `getToggleClickCount`: whether a double click folds and unfolds a node instead of opening it.
    fn folds(self) -> bool {
        self != TreeKind::Browser
    }
}

/// What an owner has its tree do.
pub(crate) struct ChangesTreeOptions {
    pub kind: TreeKind,
    /// The project's folder, by which its settings are kept.
    pub project: MachinePathBuf,
    /// A file's icon, by its path.
    pub icon: fn(&MachinePath) -> &'static str,
    /// What the check boxes include; none leaves them out (`isShowCheckboxes`).
    pub inclusion: Option<Inclusion>,
    /// The actions the owner performs on the selection, from the keyboard.
    pub actions: &'static [&'static str],
    /// Whether the owner does something at [`ChangesTreeEvent::Open`]; if not, Enter is for the dialog.
    pub opens: bool,
}

/// What opens a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Opening {
    DoubleClick,
    Enter,
}

pub(crate) enum ChangesTreeEvent {
    /// A double click or Enter (`setDoubleClickAndEnterKeyHandler`).
    Open(Opening),
    /// Whether the files read again changed it (`ChangesTree.isModelUpdateInProgress`), and not the user.
    SelectionChanged {
        from_refresh: bool,
    },
    InclusionChanged,
    /// A right click, whose row is selected (`installPopupHandler`).
    ContextMenu(Point<Pixels>),
    /// A press of a row's own button.
    Operation(Operation, Vec<MachinePathBuf>),
    /// One of the owner's actions.
    Perform(SharedString),
    /// The ignored files are to be shown or not: the owner reads the status again.
    ShowIgnored,
    /// The link of a kind with too many files to list.
    Browse(Kind),
}

pub(crate) struct ChangesTree {
    tree: Entity<Tree<NodeId>>,
    nodes: Vec<Node>,
    /// Builds the nodes, grouped.
    build: Box<dyn Fn(&Place, Grouping) -> Vec<Node>>,
    /// `ChangesGroupingSupport`'s keys.
    keys: BTreeSet<String>,
    /// Each node's position: its index at each level.
    positions: HashMap<NodeId, Vec<usize>>,
    place: Place,
    texts: stage_tree::SearchTexts,
    /// Whether it is on the screen, which decides whether the changes are new to it (`ChangesViewTreeStateStrategy`).
    is_showing: bool,
    /// Reading the files again changed the selection, which the tree is about to tell.
    selection_rebuilt: bool,
    /// The view options' popup.
    popup: Option<PopupWindow>,
    options: ChangesTreeOptions,
    /// `myHighlightProblems`: whether files with errors are underlined.
    marks_problems: bool,
}

impl EventEmitter<ChangesTreeEvent> for ChangesTree {}

impl Focusable for ChangesTree {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.tree.focus_handle(cx)
    }
}

/// Where the keymap's shortcuts of the owners' actions are bound that no menu bar entry has.
pub(crate) const KEY_CONTEXT: &str = "ChangesTree";
pub(crate) const ACTIONS: [&str; 8] = [
    "Diff.ShowDiff",
    OPEN_PREVIEW,
    "Diff.ShowStandaloneDiff",
    "$Delete",
    "ChangesView.Revert",
    "ChangesView.AddUnversioned",
    COPY_REVISION,
    GROUP_BY_MODULE,
];
/// `PreviewOnNextDiffAction`, by the action whose shortcut it has: the comparison opens as Show Diff does.
pub(crate) const OPEN_PREVIEW: &str = "NextDiff";
/// Those whose keys the tree takes for its own actions (on macOS Control+P moves the selection up).
pub(crate) const ACTIONS_BELOW_THE_TREE: [&str; 1] = [GROUP_BY_DIRECTORY];

impl ChangesTree {
    pub fn new(options: ChangesTreeOptions, cx: &mut Context<Self>) -> Self {
        let view = cx.weak_entity();
        let texts = stage_tree::SearchTexts::default();
        let kind = options.kind;
        let tree = cx.new(|cx| {
            let width_view = view.clone();
            let button_view = view.clone();
            let renderer = move |row: &TreeRow<NodeId>, state: CellState, _: &mut Window, cx: &mut App| match view.upgrade() {
                Some(view) => view.read(cx).cell(&row.id, state, view.downgrade(), cx),
                None => jolt_ui::tree::paint_nothing(),
            };
            // It doesn't scroll sideways to a row (`setHorizontalAutoScrollingEnabled`).
            let mut tree = Tree::new(TreeLayout::from_theme(cx), renderer, cx).scrolls_sideways(false).smart_expander(true);
            tree.set_cell_width(move |row, window, cx| {
                width_view.upgrade().map_or(0., |view| view.read(cx).cell_width(&row.id, window, cx))
            });
            // `ChangesTree`: `DISCONTIGUOUS_TREE_SELECTION`.
            tree.set_multiple_selection(true);
            tree.set_double_click_any_row(!kind.folds());
            if options.opens {
                tree.set_enter_rows(|id| matches!(id, NodeId::File(..)));
            } else {
                tree.leave_enter_to_dialog();
            }
            // DiffBundle `diff.count.differences.status.text` for none.
            tree.set_empty_text(Some("No differences".into()), cx);
            // `TreeHandlerEditorDiffPreview`.
            if options.actions.contains(&OPEN_PREVIEW) {
                tree.hints_ignore_selection();
            }
            // `HoverChangesTree`.
            if kind == TreeKind::Staging {
                tree.set_hover_icon(move |id, cx| button_view.upgrade()?.read(cx).hover_icon(id, button_view.clone(), cx));
            }
            let texts = texts.clone();
            tree.set_search_text(move |id: &NodeId| texts.borrow().get(id).cloned().unwrap_or_default());
            tree
        });
        cx.subscribe(&tree, |this, _, event: &TreeEvent<NodeId>, cx| match event {
            TreeEvent::Activated(_) => cx.emit(ChangesTreeEvent::Open(Opening::DoubleClick)),
            TreeEvent::Entered(_) => cx.emit(ChangesTreeEvent::Open(Opening::Enter)),
            TreeEvent::SelectionChanged(_) => {
                let from_refresh = std::mem::take(&mut this.selection_rebuilt);
                cx.emit(ChangesTreeEvent::SelectionChanged { from_refresh });
            }
            TreeEvent::ContextMenu { position, .. } => cx.emit(ChangesTreeEvent::ContextMenu(*position)),
            _ => {}
        })
        .detach();
        cx.observe_global::<ProblemFiles>(|this, cx| {
            if this.marks_problems {
                this.tree.update(cx, |_, cx| cx.notify());
            }
        })
        .detach();
        Self {
            tree,
            nodes: Vec::new(),
            build: Box::new(|_, _| Vec::new()),
            keys: options.kind.read_keys(&options.project),
            positions: HashMap::new(),
            place: Place::default(),
            texts,
            is_showing: true,
            selection_rebuilt: false,
            popup: None,
            marks_problems: kind != TreeKind::Browser,
            options,
        }
    }

    /// Underlines files with errors, as the Commit window's trees do without being told to (`highlightProblems`).
    pub fn mark_problems(&mut self) {
        self.marks_problems = true;
    }

    pub fn tree(&self) -> &Entity<Tree<NodeId>> {
        &self.tree
    }

    pub fn is_scrolled(&self, cx: &App) -> bool {
        self.tree.read(cx).is_scrolled()
    }

    pub fn has_rows(&self, cx: &App) -> bool {
        !self.tree.read(cx).rows().is_empty()
    }

    pub fn set_showing(&mut self, is_showing: bool) {
        self.is_showing = is_showing;
    }

    fn grouping(&self) -> Grouping {
        Grouping { directory: self.keys.contains(DIRECTORY), module: self.keys.contains(MODULE) }
    }

    /// Shows other files (`updateTreeModel`), whose nodes `build` makes. The Commit window's trees keep what they can of their state,
    /// a browser's nothing (`ALWAYS_RESET`): its owner opens the nodes.
    pub fn set_nodes(&mut self, place: Place, build: impl Fn(&Place, Grouping) -> Vec<Node> + 'static, cx: &mut Context<Self>) {
        self.place = place;
        self.build = Box::new(build);
        if self.options.kind == TreeKind::Browser {
            let roots = self.replace_nodes();
            self.tree.update(cx, |tree, cx| tree.set_state(roots, HashSet::new(), Vec::new(), cx));
        } else {
            self.rebuild_keeping_state(cx);
        }
        cx.notify();
    }

    /// The same, the tree keeping its state unless there is none (`ChangesTree.KEEP_NON_EMPTY`).
    pub fn set_nodes_keeping_state(
        &mut self,
        place: Place,
        build: impl Fn(&Place, Grouping) -> Vec<Node> + 'static,
        cx: &mut Context<Self>,
    ) {
        (self.place, self.build) = (place, Box::new(build));
        let tree = self.tree.read(cx);
        let state = TreeState::new(&self.nodes, tree.expanded(), &tree.selection_order());
        let roots = self.replace_nodes();
        let (expanded, selected) = state.apply(&self.nodes, true);
        let before = self.tree.read(cx).selection_order();
        self.tree.update(cx, |tree, cx| tree.set_state(roots, expanded, selected, cx));
        if state.is_empty() {
            self.reset_state(cx);
        }
        self.selection_rebuilt = self.tree.read(cx).selection_order() != before;
        cx.notify();
    }

    /// Builds the nodes, and returns the tree's.
    fn replace_nodes(&mut self) -> Vec<jolt_ui::tree::TreeNode<NodeId>> {
        fn walk(nodes: &[Node], position: &mut Vec<usize>, positions: &mut HashMap<NodeId, Vec<usize>>) {
            for (index, node) in nodes.iter().enumerate() {
                position.push(index);
                positions.insert(node.id.clone(), position.clone());
                walk(&node.children, position, positions);
                position.pop();
            }
        }
        self.nodes = (self.build)(&self.place, self.grouping());
        self.positions.clear();
        walk(&self.nodes, &mut Vec::new(), &mut self.positions);
        stage_tree::fill_search_texts(&self.texts, &self.nodes, &self.place.root, &self.place.module);
        stage_tree::tree_nodes(&self.nodes)
    }

    /// Builds the nodes again with the expansion and the selection there were (`TreeState`). A kind that had no files opens
    /// (`GitStageTreeStateStrategy`), in the Commit window the changes with all below them, which are selected if nothing is
    /// (`ChangesViewTreeStateStrategy`). The dialog's keeps nothing else, and starts with its only node open (`KEEP_NON_EMPTY`,
    /// `SpecificFilesViewDialog.resetTreeState`).
    fn rebuild_keeping_state(&mut self, cx: &mut Context<Self>) {
        fn open_all(node: &Node, expanded: &mut HashSet<NodeId>) {
            if !node.is_leaf() {
                expanded.insert(node.id.clone());
                node.children.iter().for_each(|child| open_all(child, expanded));
            }
        }
        let kind = self.options.kind;
        let is_commit = kind == TreeKind::Commit;
        let state = {
            let tree = self.tree.read(cx);
            TreeState::new(&self.nodes, tree.expanded(), &tree.selection_order())
        };
        let had_files: HashSet<Kind> = self.nodes.iter().filter(|node| !node.is_leaf()).map(Node::kind).collect();
        let roots = self.replace_nodes();
        // `SmartExpander` is off while a dialog's state is applied (`applyTreeState`).
        let (mut expanded, mut selected) = state.apply(&self.nodes, kind != TreeKind::Files);
        if let ([only], true, TreeKind::Files) = (self.nodes.as_slice(), state.is_empty(), kind) {
            jolt_ui::tree_state::open(only, true, &mut expanded);
        }
        for node in &self.nodes {
            let is_new = !had_files.contains(&node.kind()) || is_commit && !self.is_showing;
            if !is_new || stage_tree::count_nodes(&node.children) > stage_tree::EXPAND_NODES_THRESHOLD {
                continue;
            }
            match kind {
                // Its visitor goes on from nodes with a kind only, which leaves the rest to `SmartExpander`.
                TreeKind::Staging => jolt_ui::tree_state::open(node, true, &mut expanded),
                TreeKind::Commit if node.kind() == Kind::Changes => open_all(node, &mut expanded),
                _ => {}
            }
        }
        if is_commit && selected.is_empty() {
            selected.extend(self.nodes.iter().map(|node| node.id.clone()).find(|id| *id == NodeId::Kind(Kind::Changes)));
        }
        let before = self.tree.read(cx).selection_order();
        self.tree.update(cx, |tree, cx| tree.set_state(roots, expanded, selected, cx));
        self.selection_rebuilt = self.tree.read(cx).selection_order() != before;
    }

    /// Other nodes for the same files, of which the selected ones stay so (`KEEP_SELECTED_OBJECTS`): collapsed but for their folders.
    fn regroup(&mut self, cx: &mut Context<Self>) {
        fn files(node: &Node, ids: &mut Vec<NodeId>, seen: &mut HashSet<NodeId>) {
            if node.file.is_some() && seen.insert(node.id.clone()) {
                ids.push(node.id.clone());
            }
            node.children.iter().for_each(|child| files(child, ids, seen));
        }
        let (mut selected, mut seen) = (Vec::new(), HashSet::new());
        self.selected_nodes(cx).into_iter().for_each(|node| files(node, &mut selected, &mut seen));
        let roots = self.replace_nodes();
        self.tree.update(cx, |tree, cx| {
            tree.set_roots(roots, cx);
            tree.collapse_all(cx);
            tree.select_many(selected, cx);
        });
    }

    /// Whether the ignored files show.
    pub fn shows_ignored(&self) -> bool {
        let shown = self.options.kind.ignored().and_then(|(property, _)| ProjectProperties::get(&self.options.project, property));
        shown.and_then(|value| value.as_bool()).unwrap_or(false)
    }

    /// Performs a toggle of its view options (`SetChangesGroupingAction`, `ToggleShowIgnoredAction`), if `id` is one.
    pub(crate) fn toggle_option(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let (kind, project) = (self.options.kind, &self.options.project);
        let key = match id {
            GROUP_BY_DIRECTORY => DIRECTORY,
            GROUP_BY_MODULE => MODULE,
            _ => {
                let Some((property, _)) = kind.ignored().filter(|(_, action)| *action == id) else { return false };
                ProjectProperties::set(project, property, (!self.shows_ignored()).into());
                cx.emit(ChangesTreeEvent::ShowIgnored);
                return true;
            }
        };
        if !self.keys.remove(key) {
            self.keys.insert(key.to_owned());
        }
        ProjectProperties::set(project, kind.grouping_property(), self.keys.iter().cloned().collect());
        // `LocalChangesListView`'s own strategy.
        if kind == TreeKind::Commit {
            self.rebuild_keeping_state(cx)
        } else {
            self.regroup(cx)
        }
        cx.notify();
        true
    }

    /// `ChangesView.GroupBy`, and the ignored files' toggle where the tree has it.
    pub(crate) fn option_entries(&self, cx: &App) -> Vec<ListEntry> {
        let grouping = self.grouping();
        let mut entries = vec![
            // ActionsBundle `group.ChangesView.GroupBy.text`.
            ListEntry::Header("Group By".into()),
            toggle_entry(GROUP_BY_DIRECTORY, "Directory", grouping.directory, cx),
            toggle_entry(GROUP_BY_MODULE, "Module", grouping.module, cx),
        ];
        if let Some((_, action)) = self.options.kind.ignored() {
            // VcsBundle `action.vcs.log.show.separator` and GitBundle `separator.show`, then `action.ChangesView.ShowIgnored.text`.
            entries.push(ListEntry::Header("Show".into()));
            entries.push(toggle_entry(action, "Ignored Files", self.shows_ignored(), cx));
        }
        entries
    }

    /// `resetTreeState`: opened down to what is included, whose first file is selected.
    pub fn reset_state(&mut self, cx: &mut Context<Self>) {
        let included = self.options.inclusion.clone().unwrap_or_default();
        self.tree.update(cx, |tree, cx| stage_tree::reset_tree_state(tree, &self.nodes, included.borrow().files(), cx));
    }

    pub fn expand_all(&mut self, cx: &mut Context<Self>) {
        self.tree.update(cx, |tree, cx| tree.expand_all(cx));
    }

    /// `DefaultTreeExpander.collapseAll`, or `SpecificFilesViewDialog.Expander`'s, which leaves an only node open.
    pub fn collapse_all(&mut self, cx: &mut Context<Self>) {
        let is_dialog = self.options.kind == TreeKind::Files;
        self.tree.update(cx, |tree, cx| if is_dialog { tree.collapse_to_top(cx) } else { tree.collapse_all_to_top(cx) });
    }

    pub fn set_empty_text(&mut self, text: Option<SharedString>, cx: &mut Context<Self>) {
        self.tree.update(cx, |tree, cx| tree.set_empty_text(text, cx));
    }

    pub fn set_empty_lines(&mut self, lines: impl Fn(&App) -> Vec<StatusLine> + 'static, cx: &mut Context<Self>) {
        self.tree.update(cx, |tree, cx| tree.set_empty_lines(lines, cx));
    }

    fn find(&self, id: &NodeId) -> Option<&Node> {
        let (first, rest) = self.positions.get(id)?.split_first()?;
        rest.iter().try_fold(self.nodes.get(*first)?, |node, &index| node.children.get(index))
    }

    /// The selected nodes, in the order they were selected (`exactlySelected`).
    pub fn selected_nodes(&self, cx: &App) -> Vec<&Node> {
        self.tree.read(cx).selection_order().iter().filter_map(|id| self.find(id)).collect()
    }

    /// The files under the selected nodes, each once, in the order these were selected (`selected(tree).userObjects()`).
    pub fn selected_files(&self, cx: &App) -> Vec<&FileEntry> {
        // Files under different nodes differ, but for a node selected together with one above it.
        let mut seen = HashSet::new();
        self.selected_nodes(cx).into_iter().flat_map(Node::all_files).filter(|file| seen.insert((file.kind, &file.path))).collect()
    }

    /// The selected files that are there now (`VIRTUAL_FILE_ARRAY` of `VcsTreeModelData.uiDataSnapshot`).
    pub fn files_on_disk(&self, cx: &App) -> Vec<MachinePathBuf> {
        let files = self.selected_files(cx).into_iter().filter(|file| file.status != Some(jolt_git::FileStatus::Deleted));
        files::existing(files.map(|file| self.place.root.join(&file.path)).collect(), cx)
    }

    /// The file or the folder of the row selected last, if it is there now (`VIRTUAL_FILE`: `findSelectedVirtualFile`).
    pub fn lead_on_disk(&self, cx: &App) -> Option<MachinePathBuf> {
        let node = self.find(self.tree.read(cx).selected()?)?;
        let path = match &node.id {
            NodeId::Directory(_, path) => path,
            NodeId::File(..) => &node.file.as_ref().filter(|file| file.status != Some(jolt_git::FileStatus::Deleted))?.path,
            NodeId::Kind(_) | NodeId::Module(_) => return None,
        };
        Some(self.place.root.join(path)).filter(|path| files::exists(path, cx))
    }

    /// Every file, in the tree's order (`all(tree).userObjects()`).
    pub fn all_files(&self) -> Vec<&FileEntry> {
        self.nodes.iter().flat_map(Node::all_files).collect()
    }

    /// What Show Diff steps through and where it starts (`getListSelectionOrAll`): several selected files, or every one from the
    /// selected one on.
    pub fn selection_or_all(&self, cx: &App) -> (Vec<&FileEntry>, usize) {
        let selected = self.selected_files(cx);
        if selected.len() > 1 {
            return (selected, 0);
        }
        let all = self.all_files();
        let index = selected.first().and_then(|file| all.iter().position(|other| other == file)).unwrap_or(0);
        (all, index)
    }

    /// Selects the file `is_shown` holds for, as a preview that went on to it does (`ChangesTreeDiffPreviewHandler.selectChange`):
    /// unless several are selected, among which it goes.
    pub fn select_shown(&mut self, is_shown: impl Fn(&FileEntry) -> bool, cx: &mut Context<Self>) {
        fn find(nodes: &[Node], is_shown: &impl Fn(&FileEntry) -> bool) -> Option<NodeId> {
            nodes.iter().find_map(|node| match &node.file {
                Some(file) if is_shown(file) => Some(node.id.clone()),
                _ => find(&node.children, is_shown),
            })
        }
        if self.selected_files(cx).len() > 1 {
            return;
        }
        if let Some(id) = find(&self.nodes, &is_shown) {
            self.tree.update(cx, |tree, cx| tree.reveal_path_nearby(id, cx));
        }
    }

    /// Selects the files with these paths, and scrolls to one that is alone (`setSelectedChanges`).
    pub(crate) fn select_files(&mut self, paths: &[impl AsRef<MachinePath>], cx: &mut Context<Self>) {
        fn find(nodes: &[Node], paths: &[impl AsRef<MachinePath>], ids: &mut Vec<NodeId>) {
            for node in nodes {
                if node.file.as_ref().is_some_and(|file| paths.iter().any(|path| file.path == path.as_ref())) {
                    ids.push(node.id.clone());
                }
                find(&node.children, paths, ids);
            }
        }
        let mut ids = Vec::new();
        find(&self.nodes, paths, &mut ids);
        debug_assert_eq!(ids.len(), paths.len());
        self.tree.update(cx, |tree, cx| match ids.as_slice() {
            [id] => tree.select_visible_path(id.clone(), cx),
            _ => tree.select_many(ids, cx),
        });
    }

    /// Where a popup for the selection shows, in window coordinates.
    pub fn popup_location(&self, cx: &App) -> Option<Point<Pixels>> {
        self.tree.read(cx).popup_location()
    }

    /// A node's check box (`getNodeStatus`): checked, not, or in between. None without one: the tree has none, no file is under
    /// the node, or they are ignored ones (`ChangesListView.isInclusionVisible`).
    fn inclusion(&self, node: &Node) -> Option<Option<bool>> {
        let included = self.options.inclusion.as_ref().filter(|_| !node.kind().is_ignored())?.borrow();
        let files = node.all_files();
        let mut states = files.iter().map(|file| included.state(&file.path));
        let first = states.next()?;
        Some(first.filter(|_| states.all(|state| state == first)))
    }

    /// `toggleChanges`: includes all of the files, or none of them when they are already.
    fn toggle(&mut self, paths: Vec<MachinePathBuf>, cx: &mut Context<Self>) {
        let Some(inclusion) = self.options.inclusion.as_ref().filter(|_| !paths.is_empty()) else { return };
        {
            let mut included = inclusion.borrow_mut();
            let includes = paths.iter().any(|path| included.state(path) != Some(true));
            paths.iter().for_each(|path| included.set(path, includes));
        }
        cx.emit(ChangesTreeEvent::InclusionChanged);
        cx.notify();
    }

    fn toggle_node(&mut self, id: &NodeId, cx: &mut Context<Self>) {
        let paths = self.find(id).map(|node| node.all_files().into_iter().map(|file| file.path.clone()).collect());
        self.toggle(paths.unwrap_or_default(), cx);
    }

    /// `MyToggleSelectionAction`: the files under the selection, or all of them without one.
    fn toggle_selection(&mut self, cx: &mut Context<Self>) {
        let files = if self.tree.read(cx).selected().is_some() { self.selected_files(cx) } else { self.all_files() };
        let paths = files.into_iter().filter(|file| !file.kind.is_ignored()).map(|file| file.path.clone()).collect();
        self.toggle(paths, cx);
    }

    /// What Copy takes: the selected rows' texts (`ChangesBrowserNodeCopyProvider.performCopy`).
    fn copied_text(&self, cx: &App) -> Option<String> {
        let texts = self.texts.borrow();
        let selection = self.tree.read(cx).selection_order();
        let lines: Vec<&str> = selection.iter().filter_map(|id| texts.get(id).map(String::as_str)).collect();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    fn text_cell(&self, node: &Node, row_height: f32, cx: &App) -> ColoredCell {
        let cell = stage_tree::node_cell(node, |path| (self.options.icon)(&self.place.root.join(path)), row_height, cx.theme());
        // `WolfChangesFileNameDecorator.appendFileName`.
        let file = node.file.as_ref().filter(|file| self.marks_problems && !file.is_directory);
        let cell = cell.wave_under_first(file.and_then(|file| ProblemFiles::list_wave(&self.place.root.join(&file.path), cx)));
        let included = self.options.inclusion.as_ref().map(|included| included.borrow());
        let count = included.zip(node.file.as_ref()).and_then(|(included, file)| included.partly.get(&file.path).copied());
        let Some((total, included)) = count else { return cell };
        // `PartialCommitChangeNodeDecorator.appendPartialCommitState`, with `GRAY_ITALIC_ATTRIBUTES`.
        let args = [&*included.to_string(), &*total.to_string()];
        let text = crate::main_menu::message("messages.VcsBundle", "ranges.to.commit.of.ranges.size.changes", &args, cx);
        cell.append(Fragment::new(" \u{2009}", jolt_ui::current_theme::tree::foreground(cx.theme())))
            .append(Fragment::new(text, jolt_ui::current_theme::window::info_foreground(cx.theme())).italic(true))
    }

    fn cell_width(&self, id: &NodeId, window: &Window, cx: &App) -> f32 {
        let Some(node) = self.find(id) else { return 0. };
        let checkbox = if self.inclusion(node).is_some() { CHECKBOX_WIDTH } else { 0. };
        checkbox + self.text_cell(node, 0., cx).preferred_width(window, cx)
    }

    /// `ChangesTreeCellRenderer`: the check box, then the node as `ChangesBrowserNodeRenderer` draws it.
    fn cell(&self, id: &NodeId, state: CellState, view: gpui::WeakEntity<Self>, cx: &App) -> CellPainter {
        let Some(node) = self.find(id) else { return jolt_ui::tree::paint_nothing() };
        if node.is_many() {
            // Its text ends with a link to all the files.
            let kind = node.kind();
            let browse = FragmentLink::new(move |_, cx| _ = view.update(cx, |_, cx| cx.emit(ChangesTreeEvent::Browse(kind))));
            return jolt_ui::tree::paint_element(self.text_cell(node, state.row_height, cx).link_at_end(browse));
        }
        // `ChangesBrowserNodeRenderer`: the speed search's matches in all the text.
        let cell = jolt_ui::speed_search::highlight(self.text_cell(node, state.row_height, cx), usize::MAX, state.speed_search.as_deref());
        if let Some(included) = self.inclusion(node) {
            let (id, row_height, folds) = (id.clone(), state.row_height, self.options.kind.folds() && !node.is_leaf());
            return Rc::new(move |_, _| {
                let (view, id) = (view.clone(), id.clone());
                inclusion_cell(included, cell.clone(), row_height, folds, move |cx| {
                    view.update(cx, |this, cx| this.toggle_node(&id, cx)).ok();
                })
            });
        }
        jolt_ui::tree::paint_element(cell)
    }

    /// `GitStageTree`'s hover icon: stages or unstages the node's files, by the first of them.
    fn hover_icon(&self, id: &NodeId, view: gpui::WeakEntity<Self>, cx: &App) -> Option<HoverIcon> {
        let node = self.find(id)?;
        let operation = Operation::of(node)?;
        let paths: Vec<MachinePathBuf> = node.all_files().into_iter().map(|file| file.path.clone()).collect();
        Some(HoverIcon {
            icon: operation.icon(),
            tooltip: operation.text().into(),
            shortcut: ActionShortcuts::text(operation.action(), cx),
            action: Rc::new(move |_, cx| {
                let paths = paths.clone();
                view.update(cx, |_, cx| cx.emit(ChangesTreeEvent::Operation(operation, paths))).ok();
            }),
        })
    }
}

impl Render for ChangesTree {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context(KEY_CONTEXT)
            .size_full()
            // `MyEnterListener`: with several rows selected Enter opens them, whatever the lead is.
            .capture_action(cx.listener(|this, _: &ActivateSelected, _, cx| {
                if this.options.opens && this.tree.read(cx).selection().len() > 1 {
                    cx.stop_propagation();
                    cx.emit(ChangesTreeEvent::Open(Opening::Enter));
                }
            }))
            .on_action(cx.listener(|this, action: &PerformAction, _, cx| match action.id.as_ref() {
                "$Copy" => {
                    if let Some(text) = this.copied_text(cx) {
                        jolt_ui::clipboard::write(text, cx);
                    }
                }
                id if this.options.actions.contains(&id) => cx.emit(ChangesTreeEvent::Perform(action.id.clone())),
                id => {
                    if !this.toggle_option(id, cx) {
                        cx.propagate();
                    }
                }
            }))
            // A search takes the space (`IdeKeyEventDispatcher`).
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                let pressed = &event.keystroke;
                let toggles = pressed.key == "space" && !pressed.modifiers.modified() && this.options.inclusion.is_some();
                if toggles && !this.tree.read(cx).is_searching() {
                    this.toggle_selection(cx);
                    cx.stop_propagation();
                }
            }))
            .child(self.tree.clone())
    }
}

/// A toggle in a popup of view options.
pub(crate) fn toggle_entry(id: &'static str, text: impl Into<SharedString>, on: bool, cx: &App) -> ListEntry {
    let mut item = ListItem::new(id, text);
    item.shortcut = ActionShortcuts::text(id, cx);
    ListEntry::Item(item.toggle(on))
}

/// `AsyncChangesTree.getPreferredScrollableViewportSize`, in the scroll pane's border.
const VIEWPORT: (f32, f32) = (350., 400.);
const SCROLL_BORDER: f32 = 1.;

/// The preferred size of a [`browser_panel`], as a dialog packs it before the tree has its files.
pub(crate) fn browser_size(cx: &App) -> Size<f32> {
    pane_size() + size(0., action_toolbar::height(cx.theme()))
}

/// That of a tree's scroll pane.
pub(crate) fn pane_size() -> Size<f32> {
    size(VIEWPORT.0 + 2. * SCROLL_BORDER, VIEWPORT.1 + 2. * SCROLL_BORDER)
}

/// A dialog's tree in its scroll pane, under a toolbar that ends as all of these do: with the view options and, at the right, the
/// buttons that expand and collapse it (`TreeActionsToolbarPanel`).
pub(crate) fn browser_panel(
    toolbar: ActionToolbar,
    tree: &Entity<ChangesTree>,
    place: Option<&'static str>,
    window: &Window,
    cx: &App,
) -> gpui::Div {
    let pane = div().flex_1().min_h_0().child(jolt_ui::scrollbar::pane_border(tree.clone(), window, cx));
    div().size_full().flex().flex_col().child(browser_toolbar(toolbar, tree, place, cx)).child(pane)
}

/// That toolbar.
pub(crate) fn browser_toolbar(toolbar: ActionToolbar, tree: &Entity<ChangesTree>, place: Option<&'static str>, cx: &App) -> ActionToolbar {
    let has_rows = tree.read(cx).has_rows(cx);
    let button = |id: &'static str, icon: &'static str, action: &'static str, act: fn(&mut ChangesTree, &mut Context<ChangesTree>)| {
        let tree = tree.downgrade();
        ActionButton::new(id, icon).action(action, place).disabled(!has_rows).on_click(move |_, _, cx| _ = tree.update(cx, act))
    };
    let view_options = ActionButton::new("group-by", "expui/general/show.svg").action("ChangesView.GroupBy", place);
    toolbar
        .button(with_view_options(view_options, tree))
        .spacer()
        .button(button("expand-all", general::EXPAND_ALL, "ExpandAll", ChangesTree::expand_all))
        .button(button("collapse-all", general::COLLAPSE_ALL, "CollapseAll", ChangesTree::collapse_all))
}

/// A tree in a scroll pane with only a `ScrollableContentBorder` along the top (`hideViewerBorder`).
pub(crate) fn under_toolbar(tree: impl IntoElement, is_scrolled: bool, theme: &jolt_ui::Theme) -> gpui::Div {
    div().flex_1().min_h_0().border_t_1().border_color(jolt_ui::scrollbar::content_border(is_scrolled, theme)).child(tree)
}

/// Has `button` show the tree's view options (`ChangesView.GroupBy` and the groups around it), a popup group: it has the dropdown mark,
/// and its popup shows under it (`showUnderneathOf`: 2 in from its left).
pub(crate) fn with_view_options(button: ActionButton, tree: &Entity<ChangesTree>) -> ActionButton {
    let tree = tree.downgrade();
    button.dropdown(true).on_click_bounds(move |bounds, window, cx| {
        let (shown, chosen) = (tree.clone(), tree.clone());
        let entries = move |cx: &mut App| shown.read_with(cx, |tree, cx| tree.option_entries(cx)).ok();
        let choose = move |id: SharedString, cx: &mut App| _ = chosen.update(cx, |tree, cx| tree.toggle_option(&id, cx));
        let origin = window.bounds().origin + point(bounds.left() + px(2.), bounds.bottom());
        let popup = PopupWindow::open_group(entries, origin, window, choose, cx);
        tree.update(cx, |tree, _| tree.popup = popup).ok();
    })
}

/// The popup menu of a changes browser in a dialog (`ChangesBrowserBase.createPopupMenuActions`): Show
/// Diff, and Show Diff in a New Tab, which shows the same comparison over a dialog (`DiffManagerImpl.showDiffBuiltin`).
pub(crate) fn show_browser_menu<V: 'static>(
    dialog: EntityId,
    menu: fn(&mut V) -> &mut ContextMenu,
    position: Point<Pixels>,
    can_show_diff: bool,
    show_diff: fn(&mut V, &mut Context<V>),
    cx: &mut Context<V>,
) {
    let entries = move |_: &V, cx: &App| diff_items(can_show_diff, cx);
    show_dialog_menu(dialog, menu, position, entries, move |view, _, cx| show_diff(view, cx), cx);
}

/// Shows a popup menu of a view in the dialog whose content is `dialog`.
pub(crate) fn show_dialog_menu<V: 'static>(
    dialog: EntityId,
    menu: fn(&mut V) -> &mut ContextMenu,
    position: Point<Pixels>,
    entries: impl FnOnce(&V, &App) -> Vec<MenuEntry> + 'static,
    chosen: impl Fn(&mut V, &str, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) {
    let view = cx.entity();
    // The event comes while the dialog's window is being updated.
    cx.defer(move |cx| {
        let Some(window) = DialogWrapper::window_of(dialog, cx) else { return };
        let entries = entries(view.read(cx), cx);
        let shown = window.update(cx, |_, window, cx| {
            view.update(cx, |view, cx| {
                ContextMenu::show(view, menu, entries, position, move |view, id, _, cx| chosen(view, &id, cx), window, cx);
            });
        });
        if let Err(error) = shown {
            log::error!("cannot show the menu: {error}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `VIRTUAL_FILE` and `VIRTUAL_FILE_ARRAY`: a selected folder is itself the one, and its files are the several.
    #[gpui::test]
    fn a_folder_is_a_file_for_actions_on_one(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let folder = tempfile::tempdir().unwrap();
        let root = MachinePathBuf::from(folder.path());
        ProjectProperties::keep_in_memory(&root);
        std::fs::create_dir(root.join("in").as_local().unwrap()).unwrap();
        std::fs::write(root.join("in/there").as_local().unwrap(), "").unwrap();
        let _files = crate::test_support::know(&root, &["", "in"], cx);
        let options = ChangesTreeOptions {
            kind: TreeKind::Browser,
            project: root.clone(),
            icon: |_| "",
            inclusion: None,
            actions: &[],
            opens: false,
        };
        let tree = cx.new(|cx| ChangesTree::new(options, cx));
        tree.update(cx, |tree, cx| {
            let changes = ["in/there", "in/gone"].map(|path| jolt_git::Change {
                path: path.into(),
                old_path: None,
                status: jolt_git::FileStatus::Modified,
            });
            tree.set_nodes(
                Place::new(&root, &root),
                move |place, _| stage_tree::commit_changes(&changes, place, Grouping { directory: true, module: false }),
                cx,
            );
            let select = |tree: &mut ChangesTree, id: NodeId, cx: &mut Context<ChangesTree>| {
                tree.tree.update(cx, |tree, cx| tree.select(Some(id), cx));
                (tree.files_on_disk(cx), tree.lead_on_disk(cx))
            };
            tree.tree.update(cx, |tree, cx| tree.set_expanded(NodeId::Directory(Kind::Committed, "in".into()), true, cx));
            let there = vec![root.join("in/there")];
            assert_eq!(select(tree, NodeId::Directory(Kind::Committed, "in".into()), cx), (there.clone(), Some(root.join("in"))));
            let file = |path: &str| NodeId::File(Kind::Committed, Kind::Committed, path.into());
            assert_eq!(select(tree, file("in/there"), cx), (there.clone(), there.first().cloned()));
            assert_eq!(select(tree, file("in/gone"), cx), (Vec::new(), None));
        });
    }
}
