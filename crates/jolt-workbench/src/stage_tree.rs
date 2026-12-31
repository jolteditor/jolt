// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/index/ui/GitStageTree.kt
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/TreeModelBuilder.java
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/DirectoryChangesGroupingPolicy.kt
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/ChangesBrowserNode.java (getCountText, compareTo)
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/ChangesBrowserSpecificNode.java
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/ChangesBrowserIgnoredFilesNode.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/ChangesBrowserModuleNode.java
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/ChangesBrowserNodeRenderer.java
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/ChangesBrowserFilePathNode.kt (getTextPresentation, OriginInfo)
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/ChangesBrowserChangeNode.java (render)
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/ChangesTree.java (resetTreeState)
// - platform/vcs-impl/src/com/intellij/openapi/vcs/impl/ModuleVcsPathPresenter.java (getPresentableRelativePath)
// - platform/vcs-api/vcs-api-core/src/com/intellij/openapi/vcs/changes/patch/RelativePathCalculator.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/frame/VcsLogAsyncChangesTreeModel.kt (buildTreeModelSync)
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/frame/VcsLogChangesTreeComponents.kt (getText)

//! The staging area's tree (`GitStageTree`): a node for each kind of change (staged, unstaged,
//! unmerged), and under it the files grouped as chosen, by the project's
//! module and then by directory. A commit's changes in the log are grouped the same way
//! ([`commit_changes`]), and both trees draw their nodes with [`node_cell`].

use std::collections::{BTreeMap, HashSet};

use gpui::Context;
use jolt_git::{FileStatus, StatusRecord};
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::current_theme::{tree, window};
use jolt_ui::icons::nodes;
use jolt_ui::strings::{format_int, shorten_text_with_symbol};
use jolt_ui::tree::Tree;
use jolt_ui::tree_state::StateNode;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::changes_comparator::compare_paths;
use crate::file_statuses::{self, PathStatus};
use crate::log_changes::{ChangesToParent, CommitChanges, LogChange};

/// Unversioned or ignored files over this many aren't listed under their node, which has a link to a dialog with them
/// (`ChangesBrowserSpecificNode.MANY_FILES_LIMIT_DEFAULT`).
const MANY_FILES: usize = 1000;

/// VcsBundle `changes.browse`.
const BROWSE: &str = "browse";

/// The repository's and the project's folders.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Place {
    /// The repository's folder.
    pub root: MachinePathBuf,
    /// The project's folder in it, as its module, and its name.
    pub module: MachinePathBuf,
    pub name: String,
}

impl Place {
    pub(crate) fn new(repository: &MachinePath, project: &MachinePath) -> Self {
        let module = project.strip_prefix(repository).map(MachinePath::to_path_buf).unwrap_or_default();
        let name = project.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        Self { root: repository.to_owned(), module, name }
    }
}

/// `NodeKind`, in the order the tree shows them (`NodeKind.sortOrder`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Kind {
    Conflicted,
    Staged,
    Unstaged,
    Untracked,
    Ignored,
    /// The default change list (`LocalChangeList.getDefaultName`), not one of `NodeKind`, as the next ones aren't.
    Changes,
    /// `UNVERSIONED_FILES_TAG`.
    Unversioned,
    /// `IGNORED_FILES_TAG`.
    IgnoredFiles,
    /// Files listed without their status and a node above them (`ChangesBrowserNode.createFilePath(file)`).
    Paths,
    /// A commit's changes, which have no node of their own.
    Committed,
    /// Says that a merge has none.
    NoMergedConflicts,
    /// What a merge changed as against one of its parents (`ParentTag`), by the parent's place.
    ToParent(usize),
}

impl Kind {
    /// The node's text (`stage.tree.node.*`).
    pub(crate) fn text(self) -> &'static str {
        match self {
            Kind::Conflicted => "Unmerged",
            Kind::Staged => "Staged",
            Kind::Unstaged => "Unstaged",
            Kind::Untracked => "Untracked",
            Kind::Ignored => "Ignored",
            Kind::Changes => "Changes",
            Kind::Unversioned => "Unversioned Files",
            Kind::IgnoredFiles => "Ignored Files",
            // VcsLogBundle `vcs.log.changes.no.merge.conflicts.node`.
            Kind::NoMergedConflicts => "No merged conflicts",
            Kind::Committed | Kind::Paths | Kind::ToParent(_) => "",
        }
    }

    /// Whether a file belongs under this kind (`NodeKind.is`).
    fn matches(self, record: &StatusRecord) -> bool {
        match self {
            Kind::Staged => record.staged_status().is_some(),
            Kind::Unstaged => record.unstaged_status().is_some(),
            Kind::Conflicted => record.is_conflicted(),
            Kind::Untracked => record.is_untracked(),
            Kind::Ignored => record.is_ignored(),
            _ => false,
        }
    }

    /// Whether its node starts open (`ChangesBrowserNode.shouldExpandByDefault`).
    pub(crate) fn expands_by_default(self) -> bool {
        !matches!(self, Kind::ToParent(_))
    }

    /// Whether the files under it are ignored ones (`FileStatus.IGNORED`).
    pub(crate) fn is_ignored(self) -> bool {
        matches!(self, Kind::Ignored | Kind::IgnoredFiles)
    }

    /// The status a file shows under this kind (`NodeKind.status`); untracked and ignored files have none
    /// (`FileStatus.UNKNOWN`, `FileStatus.IGNORED`).
    fn status(self, record: &StatusRecord) -> Option<FileStatus> {
        match self {
            Kind::Staged => record.staged_status(),
            Kind::Unstaged => record.unstaged_status(),
            Kind::Conflicted => Some(FileStatus::Conflict),
            _ => None,
        }
    }

    /// The path a renamed file came from, under this kind (`NodeKind.origPath`).
    fn orig_path(self, record: &StatusRecord) -> Option<MachinePathBuf> {
        match self {
            Kind::Staged => record.staged_orig_path().map(Into::into),
            Kind::Unstaged => record.unstaged_orig_path().map(Into::into),
            _ => None,
        }
    }
}

/// A node, by what it stands for. Paths are relative to the repository root.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum NodeId {
    Kind(Kind),
    /// The project, as its module (`ChangesBrowserModuleNode`).
    Module(Kind),
    Directory(Kind, MachinePathBuf),
    /// A file under a kind (`GitFileStatusNode`), with the kind it is listed as: an untracked
    /// file is listed under "Unstaged" as untracked.
    File(Kind, Kind, MachinePathBuf),
}

impl NodeId {
    /// The kind node the node is under.
    pub(crate) fn kind(&self) -> Kind {
        match self {
            NodeId::Kind(kind) | NodeId::Module(kind) | NodeId::Directory(kind, _) | NodeId::File(kind, ..) => *kind,
        }
    }
}

/// A file listed in the tree: the kind it is listed as, its path and status.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileEntry {
    pub kind: Kind,
    pub path: MachinePathBuf,
    /// Whether it is a folder, ignored as a whole.
    pub is_directory: bool,
    pub status: Option<FileStatus>,
    pub orig_path: Option<MachinePathBuf>,
    /// What a renamed or moved file's name is followed by ([`origin_text`]).
    pub origin: Option<String>,
}

impl FileEntry {
    fn new(kind: Kind, path: MachinePathBuf, status: Option<FileStatus>, orig_path: Option<MachinePathBuf>, place: &Place) -> Self {
        let origin = orig_path.as_ref().and_then(|from| origin_text(&path, from, &place.module, &place.name));
        // Git lists an ignored folder with a separator at its path's end.
        let is_directory = path.as_os_str().as_encoded_bytes().ends_with(b"/");
        Self { kind, path: path.tidy(), is_directory, status, orig_path, origin }
    }
}

/// `Change.getOriginText`: where the file at `path` came from, its old name in the same folder or the old place in another
/// (VcsBundle `change.file.renamed.from.text`, `change.file.moved.from.text`). `module` is the project's folder and `name` its name.
fn origin_text(path: &MachinePath, from: &MachinePath, module: &MachinePath, name: &str) -> Option<String> {
    if path.parent() != from.parent() {
        return Some(format!("- moved from {}", moved_from(path, from, module, name)));
    }
    (path != from).then(|| format!("- renamed from {}", from.file_name().unwrap_or_default().to_string_lossy()))
}

/// `ModuleVcsPathPresenter.getPresentableRelativePath`: the way from one place to the other, or the old place in its module when that
/// is too long, the file's name left out while it is the same.
fn moved_from(path: &MachinePath, from: &MachinePath, module: &MachinePath, name: &str) -> String {
    // `RelativePathCalculator`.
    const MAX_STEPS_UP: usize = 3;
    const MAX_STEPS_DOWN: usize = 4;
    let (new, old) = (components(path), components(from));
    let same = new.iter().zip(&old).take(new.len().min(old.len()) - 1).take_while(|(new, old)| new == old).count();
    let (up, down) = (new.len() - 1 - same, &old[same..old.len() - 1]);
    let file = if new.last() == old.last() { "" } else { old.last().map_or("", String::as_str) };
    let folders = |folders: &[String]| folders.iter().map(|folder| format!("{folder}/")).collect::<String>();
    if down.len() <= MAX_STEPS_DOWN {
        let up = if up < MAX_STEPS_UP { "../".repeat(up) } else { "\u{2026}/".to_owned() };
        return format!("{up}{}{file}", folders(down));
    }
    match from.strip_prefix(module) {
        Ok(inside) => {
            let inside = components(inside);
            format!("[{name}] {name}/{}{file}", folders(&inside[..inside.len() - 1]))
        }
        Err(_) => from.display().to_string(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Node {
    pub id: NodeId,
    /// A directory's path from the node above it (`getRelativePath`), a file's name, the
    /// module's name.
    pub text: String,
    pub file: Option<FileEntry>,
    /// The files under the node, for its count (`getFileCount`).
    pub files: usize,
    /// The folders listed as such under it (`getDirectoryCount`).
    pub folders: usize,
    pub children: Vec<Node>,
    /// The folders merged into a folder's node, from the top.
    pub merged: Vec<Step>,
    /// A file's folder, shown after its name while the tree doesn't group by directory
    /// (`ChangesBrowserNode.appendParentPath`).
    pub location: Option<String>,
}

/// The tree's grouping keys (`ChangesGroupingSupport`, both on by default): by directory
/// (`DirectoryChangesGroupingPolicy`) and by module (`ModuleChangesGroupingPolicy`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Grouping {
    pub directory: bool,
    pub module: bool,
}

impl Default for Grouping {
    fn default() -> Self {
        Self { directory: true, module: true }
    }
}

impl Node {
    /// A node over others, which count for it.
    fn over(id: NodeId, text: impl Into<String>, children: Vec<Node>) -> Self {
        let (files, folders) = children.iter().fold((0, 0), |(files, folders), child| (files + child.files, folders + child.folders));
        Self { id, text: text.into(), file: None, files, folders, children, merged: Vec::new(), location: None }
    }

    /// The node of files that may be too many to list (`ChangesBrowserSpecificNode`).
    fn specific(kind: Kind, entries: Vec<FileEntry>, place: &Place, grouping: Grouping) -> Self {
        if entries.len() > MANY_FILES {
            let folders = entries.iter().filter(|entry| entry.is_directory).count();
            return Self { files: entries.len() - folders, folders, ..Self::over(NodeId::Kind(kind), kind.text(), Vec::new()) };
        }
        Self::over(NodeId::Kind(kind), kind.text(), group(kind, entries, place, grouping))
    }

    /// The kind it is under, or is itself.
    pub(crate) fn kind(&self) -> Kind {
        self.id.kind()
    }

    /// Whether it stands for files too many to list (`isManyFiles`).
    pub(crate) fn is_many(&self) -> bool {
        self.file.is_none() && self.children.is_empty() && self.files + self.folders > 0
    }

    pub(crate) fn is_leaf(&self) -> bool {
        self.children.is_empty()
    }

    /// The files under the node, the node's own included (`VcsTreeModelData.allUnder`).
    pub(crate) fn all_files(&self) -> Vec<&FileEntry> {
        let mut files = Vec::new();
        self.collect_files(&mut files);
        files
    }

    fn collect_files<'a>(&'a self, files: &mut Vec<&'a FileEntry>) {
        files.extend(self.file.as_ref());
        for child in &self.children {
            child.collect_files(files);
        }
    }

    #[cfg(test)]
    fn find(&self, id: &NodeId) -> Option<&Node> {
        if &self.id == id {
            return Some(self);
        }
        self.children.iter().find_map(|child| child.find(id))
    }
}

/// The tree's top level (`GitStateTreeModel.buildTreeModelSync`): "Staged" and "Unstaged" when
/// anything changed, "Unmerged" for conflicts, "Untracked" for too many untracked files to
/// list and "Ignored".
pub(crate) fn build(records: &[StatusRecord], place: &Place, grouping: Grouping) -> Vec<Node> {
    let mut files: BTreeMap<Kind, Vec<FileEntry>> = BTreeMap::new();
    if records.iter().any(|record| !record.is_ignored()) {
        files.entry(Kind::Staged).or_default();
        files.entry(Kind::Unstaged).or_default();
    }
    let mut untracked = Vec::new();
    for record in records {
        for kind in [Kind::Staged, Kind::Unstaged, Kind::Conflicted, Kind::Untracked, Kind::Ignored] {
            if !kind.matches(record) {
                continue;
            }
            let entry = FileEntry::new(kind, record.path.clone().into(), kind.status(record), kind.orig_path(record), place);
            if kind == Kind::Untracked {
                untracked.push(entry);
            } else {
                files.entry(kind).or_default().push(entry);
            }
        }
    }
    // Untracked files are listed under "Unstaged", unless there are too many
    // (`createUntrackedNode`).
    let mut nodes = Vec::new();
    if untracked.len() > MANY_FILES {
        nodes.push(Node::specific(Kind::Untracked, untracked, place, grouping));
    } else if !untracked.is_empty() {
        files.entry(Kind::Unstaged).or_default().extend(untracked);
    }
    nodes.extend(files.remove(&Kind::Ignored).map(|ignored| Node::specific(Kind::Ignored, ignored, place, grouping)));
    for (kind, entries) in files {
        nodes.push(kind_node(kind, entries, place, grouping));
    }
    nodes.sort_by_key(|node| node.id.kind());
    nodes
}

/// A commit's changes as `VcsLogChangesBrowser` shows them (`TreeModelBuilder.setChanges`): by
/// module and directory, with no kind node above them.
pub(crate) fn commit_changes(changes: &[jolt_git::Change], place: &Place, grouping: Grouping) -> Vec<Node> {
    group(Kind::Committed, change_entries(Kind::Committed, changes, place), place, grouping)
}

/// A merge's changes with those to each of its parents (`VcsLogAsyncChangesTreeModel.buildTreeModelSync`).
pub(crate) fn merge_changes(changes: &CommitChanges, place: &Place, grouping: Grouping) -> Vec<Node> {
    let shown = |changes: &[LogChange]| changes.iter().map(LogChange::as_change).collect::<Vec<_>>();
    let mut nodes = commit_changes(&shown(&changes.own), place, grouping);
    if nodes.is_empty() {
        nodes.push(kind_node(Kind::NoMergedConflicts, Vec::new(), place, grouping));
    }
    let to_parents = changes.to_parents.iter().enumerate().filter(|(_, parent)| !parent.changes.is_empty());
    nodes.extend(to_parents.map(|(at, parent)| {
        let kind = Kind::ToParent(at);
        let entries = change_entries(kind, &shown(&parent.changes), place);
        Node::over(NodeId::Kind(kind), to_parent_text(parent), group(kind, entries, place, grouping))
    }));
    nodes
}

/// `VcsLogChangesTreeComponents.getText` (VcsLogBundle `vcs.log.changes.changes.to.parent.node`).
fn to_parent_text(parent: &ChangesToParent) -> String {
    const LONGEST_SUBJECT: usize = 50;
    let hash = crate::change_diff::short_hash(&parent.hash);
    let subject = shorten_text_with_symbol(&parent.subject, LONGEST_SUBJECT, 0, "...");
    format!("Changes to {hash} {subject}")
}

/// The local changes as `LocalChangesBrowser` shows them (`TreeModelBuilder.setChangeLists`): under their change list,
/// the default one, a leaf without changes.
pub(crate) fn local_changes(changes: &[jolt_git::Change], place: &Place, grouping: Grouping) -> Vec<Node> {
    vec![kind_node(Kind::Changes, change_entries(Kind::Changes, changes, place), place, grouping)]
}

/// The files outside version control or the ignored ones (`TreeModelBuilder.setUnversioned`, `setIgnored`), if there are any.
pub(crate) fn other_files(kind: Kind, files: &[MachinePathBuf], place: &Place, grouping: Grouping) -> Option<Node> {
    (!files.is_empty()).then(|| Node::specific(kind, path_entries(kind, files, place), place, grouping))
}

/// Files with no node of their kind above them (`TreeModelBuilder.buildFromFilePaths`, `buildFromVirtualFiles`).
pub(crate) fn plain_files(kind: Kind, files: &[MachinePathBuf], place: &Place, grouping: Grouping) -> Vec<Node> {
    group(kind, path_entries(kind, files, place), place, grouping)
}

fn path_entries(kind: Kind, files: &[MachinePathBuf], place: &Place) -> Vec<FileEntry> {
    files.iter().map(|path| FileEntry::new(kind, path.clone(), None, None, place)).collect()
}

fn kind_node(kind: Kind, entries: Vec<FileEntry>, place: &Place, grouping: Grouping) -> Node {
    Node::over(NodeId::Kind(kind), kind.text(), group(kind, entries, place, grouping))
}

fn change_entries(kind: Kind, changes: &[jolt_git::Change], place: &Place) -> Vec<FileEntry> {
    let entry = |change: &jolt_git::Change| {
        FileEntry::new(kind, change.path.clone().into(), Some(change.status), change.old_path.clone().map(Into::into), place)
    };
    changes.iter().map(entry).collect()
}

/// How many nodes there are, those below included (`TreeUtil.hasManyNodes`).
pub(crate) fn count_nodes(nodes: &[Node]) -> usize {
    nodes.iter().map(|node| 1 + count_nodes(&node.children)).sum()
}

/// `ChangesTree.EXPAND_NODES_THRESHOLD`.
pub(crate) const EXPAND_NODES_THRESHOLD: usize = 30_000;

/// How a tree with check boxes opens (`ChangesTree.resetTreeState`): everything expanded, but for what has nothing in `included` if
/// that holds something, and its first file selected. A huge tree stays closed.
pub(crate) fn reset_tree_state(
    tree: &mut Tree<NodeId>,
    nodes: &[Node],
    included: &HashSet<MachinePathBuf>,
    cx: &mut Context<Tree<NodeId>>,
) {
    let (expanded, first) = opening_state(nodes, included);
    tree.set_expanded_set(expanded, cx);
    if let Some(first) = first {
        tree.select_path_centered(first, cx);
    }
}

fn opening_state(nodes: &[Node], included: &HashSet<MachinePathBuf>) -> (HashSet<NodeId>, Option<NodeId>) {
    /// Whether something below is included.
    fn walk(nodes: &[Node], included: &HashSet<MachinePathBuf>, expanded: &mut HashSet<NodeId>, first: &mut Option<NodeId>) -> bool {
        let mut any = false;
        for node in nodes.iter().filter(|node| node.kind().expands_by_default()) {
            let is_included = match &node.file {
                Some(file) => included.contains(&file.path),
                None => walk(&node.children, included, expanded, first),
            };
            if node.file.is_some() && is_included {
                first.get_or_insert_with(|| node.id.clone());
            }
            if !node.is_leaf() && (is_included || included.is_empty()) {
                expanded.insert(node.id.clone());
            }
            any |= is_included;
        }
        any
    }
    if count_nodes(nodes) > EXPAND_NODES_THRESHOLD {
        // `TreeUtil.collapseAll`: a single node at the top stays open.
        return (nodes.iter().filter(|_| nodes.len() == 1).map(|node| node.id.clone()).collect(), None);
    }
    let (mut expanded, mut first) = (HashSet::new(), None);
    walk(nodes, included, &mut expanded, &mut first);
    (expanded, first)
}

/// A node as `ChangesBrowserNodeRenderer` draws it: a kind in bold with its count, the module
/// with its count and its folder, a folder with its count, a file in its status color with the
/// icon given.
pub(crate) fn node_cell(
    node: &Node,
    file_icon: impl FnOnce(&MachinePath) -> &'static str,
    row_height: f32,
    theme: &jolt_ui::Theme,
) -> ColoredCell {
    let grey = window::info_foreground(theme);
    let foreground = tree::foreground(theme);
    // `FontUtil.spaceAndThinSpace`.
    let thin_space = " \u{2009}";
    let count = if node.file.is_none() { count_text(node.files, node.folders) } else { String::new() };
    let count = if count.is_empty() { count } else { format!("{thin_space}{count}") };
    let cell = ColoredCell::new(row_height);
    match &node.id {
        // `ChangesBrowserSpecificNode`'s own attributes.
        NodeId::Kind(kind) => {
            let is_plain = matches!(kind, Kind::Unversioned | Kind::IgnoredFiles | Kind::NoMergedConflicts | Kind::ToParent(_));
            let text = if is_plain { Fragment::new(node.text.clone(), foreground) } else { Fragment::bold(node.text.clone(), foreground) };
            let cell = cell.append(text).append(Fragment::new(count, grey));
            if !node.is_many() {
                return cell;
            }
            // VcsBundle `changes.browse`.
            let link = theme.color_or("Link.activeForeground", 0x548AF7);
            cell.append(Fragment::new(" ", foreground)).append(Fragment::new(BROWSE, link).underline(true))
        }
        NodeId::Module(_) => cell
            .icon(nodes::MODULE)
            .append(Fragment::new(node.text.clone(), foreground))
            .append(Fragment::new(count, grey))
            .append(Fragment::new(format!("{thin_space}{}", node.text), grey)),
        NodeId::Directory(..) => {
            cell.icon(nodes::FOLDER).append(Fragment::new(node.text.clone(), foreground)).append(Fragment::new(count, grey))
        }
        NodeId::File(_, kind, path) => {
            let status = node.file.as_ref().and_then(|file| file.status);
            let is_directory = node.file.as_ref().is_some_and(|file| file.is_directory);
            let color = match kind {
                Kind::Paths => foreground,
                kind if kind.is_ignored() => file_statuses::status_color(PathStatus::Ignored, theme),
                _ => file_statuses::status_color(status, theme),
            };
            let icon = if is_directory { nodes::FOLDER } else { file_icon(path) };
            let cell = cell.icon(icon).append(Fragment::new(node.text.clone(), color));
            let cell = match node.file.as_ref().and_then(|file| file.origin.as_ref()) {
                Some(origin) => cell.append(Fragment::new(format!("{thin_space}{origin}"), foreground)),
                None => cell,
            };
            // `GRAYED_ATTRIBUTES` after `spaceAndThinSpace`.
            match &node.location {
                Some(location) => cell.append(Fragment::new(format!("{thin_space}{location}"), grey)),
                None => cell,
            }
        }
    }
}

/// The nodes' texts for the tree's speed search (`ChangesBrowserNode.TO_TEXT_CONVERTER`), kept by
/// the tree's owner and refreshed with its nodes.
pub(crate) type SearchTexts = std::rc::Rc<std::cell::RefCell<std::collections::HashMap<NodeId, String>>>;

/// Fills `texts` with each node's `getTextPresentation`: a kind's and the module's text; a
/// directory's path from the node with a path above it (a directory, or the module at its root,
/// `NodeWithFilePath`), or with none (a kind) its path from the home folder (`getRelativePath` with
/// no project); a file the same as a directory when it is a path node (the staging area's
/// `ChangesBrowserGitFileStatusNode`, or an unversioned file), or its name when it is a change
/// (`ChangesBrowserChangeNode`: a local or a commit's). `module` is the module's folder from the root.
pub(crate) fn fill_search_texts(texts: &SearchTexts, nodes: &[Node], root: &MachinePath, module: &MachinePath) {
    fn walk(
        nodes: &[Node],
        parent_dir: Option<&MachinePath>,
        root: &MachinePath,
        module: &MachinePath,
        out: &mut std::collections::HashMap<NodeId, String>,
    ) {
        let path_text = |path: &MachinePath| match parent_dir.and_then(|parent| path.strip_prefix(parent).ok()) {
            Some(relative) => relative.display().to_string(),
            None => crate::project_widget::path_to_display(&root.join(path)),
        };
        for node in nodes {
            let (text, dir) = match &node.id {
                NodeId::Kind(_) => (node.text.clone(), None),
                NodeId::Module(_) => (node.text.clone(), Some(module)),
                NodeId::Directory(_, path) => (path_text(path), Some(path.as_path())),
                NodeId::File(Kind::Changes | Kind::Committed | Kind::ToParent(_), ..) => (node.text.clone(), None),
                NodeId::File(_, _, path) => (path_text(path), None),
            };
            out.insert(node.id.clone(), text);
            walk(&node.children, dir, root, module, out);
        }
    }
    let mut out = std::collections::HashMap::new();
    walk(nodes, None, root, module, &mut out);
    *texts.borrow_mut() = out;
}

/// `ChangesBrowserNode.getCountText`, without the space before it (`changes.nodetitle.changecount`,
/// `changes.nodetitle.directory.changecount`, `changes.nodetitle.directory.file.changecount`).
fn count_text(files: usize, folders: usize) -> String {
    let folders_count = || format!("{} {}", format_int(folders), if folders == 1 { "directory" } else { "directories" });
    match (files, folders) {
        (0, 0) => String::new(),
        (files, 0) => files_count(files),
        (0, _) => folders_count(),
        _ => format!("{} and {}", folders_count(), files_count(files)),
    }
}

pub(crate) fn files_count(count: usize) -> String {
    format!("{} {}", format_int(count), if count == 1 { "file" } else { "files" })
}

/// Which way leads to a node from the tree's top (`TreeState`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Node(NodeId),
    /// A folder, from the repository's or, above it, from the disk's root (`AbstractChangesBrowserFilePathNode.getPathElementId`).
    Folder(MachinePathBuf),
    /// The first of merged folders, by its name (`addCollapsedParent`).
    Name(String),
}

impl StateNode for Node {
    type Id = NodeId;
    type Element = Step;

    fn id(&self) -> &NodeId {
        &self.id
    }

    fn children(&self) -> &[Self] {
        &self.children
    }

    fn elements(&self, _: Option<&Self>) -> Vec<Step> {
        let own = match &self.id {
            NodeId::Directory(_, path) => Step::Folder(path.clone()),
            id => Step::Node(id.clone()),
        };
        self.merged.iter().cloned().chain([own]).collect()
    }
}

/// The tree's structure for the shared tree component.
pub(crate) fn tree_nodes(nodes: &[Node]) -> Vec<jolt_ui::tree::TreeNode<NodeId>> {
    nodes
        .iter()
        .map(|node| jolt_ui::tree::TreeNode { id: node.id.clone(), leaf: node.is_leaf(), children: tree_nodes(&node.children) })
        .collect()
}

/// A folder while the tree is built: its sub-folders and its files.
#[derive(Default)]
struct Folder {
    folders: BTreeMap<String, Folder>,
    files: Vec<FileEntry>,
}

impl Folder {
    fn insert(&mut self, components: &[String], entry: FileEntry) {
        match components.split_first() {
            Some((first, rest)) => self.folders.entry(first.clone()).or_default().insert(rest, entry),
            None => self.files.push(entry),
        }
    }
}

/// The files of a kind grouped by module and directory (`ModuleChangesGroupingPolicy`,
/// `DirectoryChangesGroupingPolicy`): files in the project go under its module node, the
/// module's own folder merged into it; others under folders from the disk's root, of which the
/// repository's, whose own text is empty, is merged with the ones above it. Without
/// the module key every file goes under those folders; without the directory
/// key the files are listed flat, each with its folder (`VcsPresentablePath` from the single
/// root: the repository's name for its own files).
fn group(kind: Kind, entries: Vec<FileEntry>, place: &Place, grouping: Grouping) -> Vec<Node> {
    let (module, name) = (place.module.as_path(), place.name.as_str());
    let mut in_module = Vec::new();
    let mut outside = Vec::new();
    for entry in entries {
        let parent = entry.path.parent().unwrap_or(MachinePath::new(""));
        if grouping.module && parent.starts_with(module) {
            in_module.push(entry);
        } else {
            outside.push(entry);
        }
    }
    let folder = |entries: Vec<FileEntry>, base: &MachinePath| {
        let mut folder = Folder::default();
        for entry in entries {
            let parent = entry.path.parent().unwrap_or(MachinePath::new(""));
            folder.insert(&components(parent.strip_prefix(base).unwrap_or(parent)), entry);
        }
        folder
    };
    let mut nodes = Vec::new();
    if !in_module.is_empty() {
        let children =
            if grouping.directory { folder_children(kind, folder(in_module, module), module) } else { flat_files(kind, in_module, name) };
        nodes.push(Node::over(NodeId::Module(kind), name, children));
    }
    if !grouping.directory {
        nodes.extend(flat_files(kind, outside, name));
    } else if !outside.is_empty() {
        let root = MachinePath::new("");
        // From the disk's root, whose name is empty.
        let mut above: Vec<&MachinePath> = place.root.ancestors().skip(1).collect();
        above.pop();
        let merged = std::iter::once(Step::Name(String::new())).chain(above.into_iter().rev().map(|path| Step::Folder(path.to_owned())));
        nodes.push(directory_node(kind, folder(outside, root), root, root.to_owned(), merged.collect()));
    }
    nodes
}

/// Files without directory nodes, folders before files, ordered as `ChangesComparator` orders a flat list: by name,
/// then by path.
fn flat_files(kind: Kind, entries: Vec<FileEntry>, root_name: &str) -> Vec<Node> {
    let mut files: Vec<Node> = entries
        .into_iter()
        .map(|entry| {
            let location = match entry.path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
                Some(parent) => parent.to_string_lossy().into_owned(),
                None => root_name.to_owned(),
            };
            let mut node = file_node(kind, entry);
            node.location = Some(location);
            node
        })
        .collect();
    files.sort_by(compare_nodes);
    files
}

fn file_node(kind: Kind, entry: FileEntry) -> Node {
    let is_directory = entry.is_directory;
    Node {
        id: NodeId::File(kind, entry.kind, entry.path.clone()),
        text: entry.path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
        file: Some(entry),
        files: usize::from(!is_directory),
        folders: usize::from(is_directory),
        children: Vec::new(),
        merged: Vec::new(),
        location: None,
    }
}

/// `TreeModelBuilder.BROWSER_NODE_COMPARATOR` of folders and files: folders first (`getSortWeight`), then by the class of node, then
/// `compareFilePaths`. The staging area's ignored folders are of another class than the ones that files are grouped by
/// (`ChangesBrowserGitFileStatusNode`), whose name comes later.
fn compare_nodes(a: &Node, b: &Node) -> std::cmp::Ordering {
    compare_nodes_at((a, MachinePath::new(node_path(a))), (b, MachinePath::new(node_path(b))))
}

/// The same for nodes as if they had these paths.
fn compare_nodes_at((a, path_of_a): (&Node, &MachinePath), (b, path_of_b): (&Node, &MachinePath)) -> std::cmp::Ordering {
    let is_directory = |node: &Node| node.file.as_ref().is_none_or(|file| file.is_directory);
    let is_status = |node: &Node| node.file.is_some() && node.kind() == Kind::Ignored;
    let by_class = || is_status(a).cmp(&is_status(b));
    is_directory(b)
        .cmp(&is_directory(a))
        .then_with(by_class)
        .then_with(|| compare_paths(path_of_a, is_directory(a), path_of_b, is_directory(b), true))
}

fn components(path: &MachinePath) -> Vec<String> {
    path.components().map(|component| component.as_os_str().to_string_lossy().into_owned()).collect()
}

/// The nodes in the folder at `path`, sorted as they are before folders are merged (`TreeModelBuilder.build`).
fn folder_children(kind: Kind, folder: Folder, path: &MachinePath) -> Vec<Node> {
    let folders = folder.folders.into_iter().map(|(name, sub)| {
        let at = path.join(name);
        (directory_node(kind, sub, path, at.clone(), Vec::new()), at)
    });
    let files = folder.files.into_iter().map(|entry| {
        let at = entry.path.clone();
        (file_node(kind, entry), at)
    });
    let mut nodes: Vec<(Node, MachinePathBuf)> = folders.chain(files).collect();
    nodes.sort_by(|(a, path_of_a), (b, path_of_b)| compare_nodes_at((a, path_of_a), (b, path_of_b)));
    nodes.into_iter().map(|(node, _)| node).collect()
}

/// The node of the folder at `path` in the one at `above`, merged with its only sub-folder while it has nothing else
/// (`collapseDirectories`). `merged` are the folders already merged with it.
fn directory_node(kind: Kind, mut folder: Folder, above: &MachinePath, mut path: MachinePathBuf, mut merged: Vec<Step>) -> Node {
    while folder.files.is_empty() && folder.folders.len() == 1 {
        let (name, only) = folder.folders.pop_first().expect("one folder");
        merged.push(if merged.is_empty() {
            Step::Name(path.file_name().unwrap_or_default().to_string_lossy().into_owned())
        } else {
            Step::Folder(path.clone())
        });
        path = path.join(name);
        folder = only;
    }
    let text = path.strip_prefix(above).unwrap_or(&path).to_string_lossy().into_owned();
    let children = folder_children(kind, folder, &path);
    Node { merged, ..Node::over(NodeId::Directory(kind, path), text, children) }
}

fn node_path(node: &Node) -> &MachinePath {
    match &node.id {
        NodeId::Directory(_, path) | NodeId::File(_, _, path) => path,
        _ => MachinePath::new(""),
    }
}

/// The visible rows, depth first: each node with its depth (the kinds at 1).
#[cfg(test)]
pub(crate) fn rows<'a>(nodes: &'a [Node], expanded: &impl Fn(&NodeId) -> bool) -> Vec<(&'a Node, usize)> {
    fn walk<'a>(nodes: &'a [Node], depth: usize, expanded: &impl Fn(&NodeId) -> bool, rows: &mut Vec<(&'a Node, usize)>) {
        for node in nodes {
            rows.push((node, depth));
            if !node.is_leaf() && expanded(&node.id) {
                walk(&node.children, depth + 1, expanded, rows);
            }
        }
    }
    let mut rows = Vec::new();
    walk(nodes, 1, expanded, &mut rows);
    rows
}

#[cfg(test)]
fn find<'a>(nodes: &'a [Node], id: &NodeId) -> Option<&'a Node> {
    nodes.iter().find_map(|node| node.find(id))
}

/// What a node's hover button does (`StagingAreaOperation`): stage unstaged and untracked
/// files, unstage staged ones. The first file under the node decides (`GitStageTree`'s hover
/// icon).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Operation {
    Add,
    Reset,
    /// `GitRevertOperation`: the unstaged changes dropped.
    Revert,
}

impl Operation {
    pub(crate) fn of(node: &Node) -> Option<Self> {
        let first = node.all_files().into_iter().next()?;
        match first.kind {
            Kind::Unstaged | Kind::Untracked => Some(Operation::Add),
            Kind::Staged => Some(Operation::Reset),
            _ => None,
        }
    }

    /// `StagingAreaOperation.actionText`.
    pub(crate) fn text(self) -> &'static str {
        match self {
            Operation::Add => "Stage",
            Operation::Reset => "Unstage",
            Operation::Revert => "Rollback",
        }
    }

    pub(crate) fn action(self) -> &'static str {
        match self {
            Operation::Add => "Git.Stage.Add",
            Operation::Reset => "Git.Stage.Reset",
            Operation::Revert => "Git.Stage.Revert",
        }
    }

    pub(crate) fn icon(self) -> &'static str {
        match self {
            Operation::Add => "expui/general/add.svg",
            Operation::Reset => "expui/general/remove.svg",
            Operation::Revert => "expui/vcs/revert.svg",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(index: char, work_tree: char, path: &str) -> StatusRecord {
        StatusRecord { index, work_tree, path: path.into(), orig_path: None }
    }

    fn place(module: &str, name: &str) -> Place {
        Place { root: "/a/b/repo".into(), module: module.into(), name: name.into() }
    }

    fn texts(nodes: &[Node]) -> String {
        rows(nodes, &|_| true)
            .into_iter()
            .map(|(node, _)| if node.text.is_empty() { "-" } else { &node.text })
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn merges_list_what_they_changed_for_each_parent() {
        let side = |path: &str| Some(crate::log_changes::Side { hash: "h".into(), path: path.into() });
        let change = |path: &str| LogChange::new(side(path), side(path));
        let parent = |hash: &str, subject: &str, paths: &[&str]| ChangesToParent {
            hash: hash.into(),
            subject: subject.into(),
            changes: paths.iter().map(|path| change(path)).collect(),
        };
        let long = "A subject that is longer than fifty characters, so cut off";
        let to_parents = vec![parent("0123456789", "One", &["in/a", "b"]), parent("a", "Two", &[]), parent("abcdef012345", long, &["b"])];
        let changes = CommitChanges { own: vec![change("b")], to_parents };
        let place = place("", "app");
        let grouping = Grouping { directory: true, module: false };
        let nodes = merge_changes(&changes, &place, grouping);
        let cut_off = "Changes to abcdef01 A subject that is longer than fifty characters,...";
        assert_eq!(texts(&nodes), format!("- b Changes to 01234567 One - in a b {cut_off} - b"));
        // The parents' groups start closed.
        let (expanded, _) = opening_state(&nodes, &HashSet::new());
        assert!(!expanded.is_empty() && expanded.iter().all(|id| id.kind() == Kind::Committed));
        assert_eq!(nodes[1].files, 2);

        let nodes = merge_changes(&CommitChanges { own: Vec::new(), ..changes }, &place, grouping);
        assert_eq!(texts(&nodes[..1]), "No merged conflicts");
        assert!(!nodes[0].is_many());
    }

    #[test]
    fn opens_down_to_what_is_included() {
        let change = |path: &str| jolt_git::Change { path: path.into(), old_path: None, status: FileStatus::Modified };
        let nodes = local_changes(&["a/x.txt", "b/y.txt", "b/z.txt"].map(change), &place("", "app"), Grouping::default());
        let open = |included: &[&str]| {
            let (expanded, first) = opening_state(&nodes, &included.iter().map(MachinePathBuf::from).collect());
            let shown = rows(&nodes, &|id| expanded.contains(id)).into_iter().map(|(node, _)| node.text.to_string()).collect::<Vec<_>>();
            (shown.join(" "), first.and_then(|id| find(&nodes, &id).map(|node| node.text.to_string())))
        };
        assert_eq!(open(&[]), ("Changes app a x.txt b y.txt z.txt".into(), None));
        assert_eq!(open(&["b/z.txt"]), ("Changes app a b y.txt z.txt".into(), Some("z.txt".into())));
    }

    /// The reference's order of a commit's files: by the first of merged folders.
    #[test]
    fn folders_are_sorted_before_they_are_merged() {
        let change = |path: &str| jolt_git::Change { path: path.into(), old_path: None, status: FileStatus::Modified };
        let nodes =
            local_changes(&["rv/sub/deep/new.txt", "rv/a.txt", "rv/in/ren.txt"].map(change), &place("", "app"), Grouping::default());
        let deep = MachinePath::new("sub").join("deep");
        assert_eq!(texts(&nodes), format!("Changes app rv in ren.txt {} new.txt a.txt", deep.display()));
    }

    #[test]
    fn a_renamed_or_moved_file_says_where_it_was() {
        let text = |path: &str, from: &str| origin_text(MachinePath::new(path), MachinePath::new(from), MachinePath::new("app"), "demo");
        assert_eq!(text("app/new.txt", "app/old.txt").as_deref(), Some("- renamed from old.txt"));
        assert_eq!(text("app/a.txt", "app/a.txt"), None);
        assert_eq!(text("app/b/a.txt", "app/a.txt").as_deref(), Some("- moved from ../"));
        assert_eq!(text("app/a.txt", "app/b/c.txt").as_deref(), Some("- moved from b/c.txt"));
        assert_eq!(text("app/1/2/3/a.txt", "app/x/a.txt").as_deref(), Some("- moved from \u{2026}/x/"));
        assert_eq!(text("app/a.txt", "app/1/2/3/4/5/b.txt").as_deref(), Some("- moved from [demo] demo/1/2/3/4/5/b.txt"));
        assert_eq!(text("a.txt", "1/2/3/4/5/a.txt").as_deref(), Some("- moved from 1/2/3/4/5/a.txt"));
    }

    #[test]
    fn groups_files_by_kind_module_and_directory() {
        let records = [
            record(' ', 'D', "NOTES.txt"),
            record('M', 'M', "README.md"),
            record('A', ' ', "src/version.rs"),
            record('?', '?', ".idea/a.xml"),
            record('?', '?', ".idea/b.xml"),
            record('?', '?', "todo.txt"),
            record(' ', 'M', "a/b/c/deep.rs"),
        ];
        let nodes = build(&records, &place("", "gitdemo"), Grouping::default());
        let texts: Vec<(usize, String, usize)> =
            rows(&nodes, &|_| true).into_iter().map(|(node, depth)| (depth, node.text.clone(), node.files)).collect();
        // Folders show with the system's own separator (`FileUtil.toSystemDependentName`).
        let deep = ["a", "b", "c"].join(std::path::MAIN_SEPARATOR_STR);
        let expected = [
            (1, "Staged", 2),
            (2, "gitdemo", 2),
            (3, "src", 1),
            (4, "version.rs", 1),
            (3, "README.md", 1),
            (1, "Unstaged", 6),
            (2, "gitdemo", 6),
            (3, ".idea", 2),
            (4, "a.xml", 1),
            (4, "b.xml", 1),
            (3, &deep, 1),
            (4, "deep.rs", 1),
            (3, "NOTES.txt", 1),
            (3, "README.md", 1),
            (3, "todo.txt", 1),
        ];
        let expected: Vec<(usize, String, usize)> = expected.iter().map(|(d, t, f)| (*d, t.to_string(), *f)).collect();
        assert_eq!(texts, expected);

        let unstaged = find(&nodes, &NodeId::Kind(Kind::Unstaged)).unwrap();
        assert_eq!(Operation::of(unstaged), Some(Operation::Add));
        let staged = find(&nodes, &NodeId::Kind(Kind::Staged)).unwrap();
        assert_eq!(Operation::of(staged), Some(Operation::Reset));
        let todo = find(&nodes, &NodeId::File(Kind::Unstaged, Kind::Untracked, MachinePathBuf::from("todo.txt"))).unwrap();
        assert_eq!(todo.file.as_ref().unwrap().status, None);
    }

    #[test]
    fn keeps_empty_kinds_and_files_outside_the_project() {
        let records = [record('M', ' ', "lib/x.rs"), record('M', ' ', "app/main.rs")];
        let nodes = build(&records, &place("app", "app"), Grouping::default());
        let texts: Vec<String> = rows(&nodes, &|_| true).into_iter().map(|(node, _)| node.text.clone()).collect();
        assert_eq!(texts, ["Staged", "app", "main.rs", "lib", "x.rs", "Unstaged"]);
        assert!(build(&[], &place("", "p"), Grouping::default()).is_empty());
    }

    #[test]
    fn folders_start_at_the_repository_without_a_module() {
        let directory = Grouping { directory: true, module: false };
        let shown = |files: &[&str]| {
            let files: Vec<MachinePathBuf> = files.iter().map(MachinePathBuf::from).collect();
            texts(&plain_files(Kind::Paths, &files, &place("app", "app"), directory))
        };
        // The repository's own folder has no text.
        assert_eq!(shown(&["app/a.txt", "b.txt"]), "- app a.txt b.txt");
        assert_eq!(shown(&["app/x/a.txt", "app/x/b.txt"]), format!("app{}x a.txt b.txt", std::path::MAIN_SEPARATOR));
        // With the module the files outside it are in such a folder too.
        let files = ["app/a.txt", "lib/b.txt", "c.txt"].map(MachinePathBuf::from);
        assert_eq!(texts(&plain_files(Kind::Paths, &files, &place("app", "app"), Grouping::default())), "app a.txt - lib b.txt c.txt");
    }

    #[test]
    fn puts_the_staging_areas_ignored_folders_below_the_others() {
        let folders = Grouping { directory: true, module: false };
        let texts_of = |kind| {
            let files = path_entries(kind, &["a/", "b/x.log", "c.log"].map(MachinePathBuf::from), &place("", "app"));
            texts(&group(kind, files, &place("", "app"), folders))
        };
        assert_eq!(texts_of(Kind::IgnoredFiles), "- a b x.log c.log");
        assert_eq!(texts_of(Kind::Ignored), "- b x.log a c.log");
    }

    #[test]
    fn lists_ignored_folders_and_counts_what_is_too_much() {
        let flat = Grouping { directory: false, module: false };
        let node = |files: &[MachinePathBuf]| other_files(Kind::IgnoredFiles, files, &place("", "app"), flat).unwrap();
        let ignored = node(&["a.log", "a/target/", "out/"].map(MachinePathBuf::from));
        assert_eq!(texts(&[ignored.clone()]), "Ignored Files out target a.log");
        assert_eq!(count_text(ignored.files, ignored.folders), "2 directories and 1 file");
        assert_eq!(ignored.children[1].location.as_deref(), Some("a"));
        assert!(!ignored.is_many());
        let many = node(&(0..=MANY_FILES).map(|index| format!("{index}.log").into()).collect::<Vec<_>>());
        assert!(many.is_many() && many.is_leaf());
        assert_eq!(count_text(many.files, many.folders), "1,001 files");
        assert_eq!(count_text(0, 1), "1 directory");
    }

    #[test]
    fn a_folder_counts_as_every_folder_it_stands_for() {
        let directory = Grouping { directory: true, module: false };
        let files = ["app/a.txt", "b.txt"].map(MachinePathBuf::from);
        let nodes = plain_files(Kind::Paths, &files, &place("", "app"), directory);
        let folder = |path: &str| Step::Folder(path.into());
        assert_eq!(nodes[0].elements(None), [Step::Name(String::new()), folder("/a"), folder("/a/b"), folder("")]);
        assert_eq!(nodes[0].children[0].elements(None), [folder("app")]);
    }
}
