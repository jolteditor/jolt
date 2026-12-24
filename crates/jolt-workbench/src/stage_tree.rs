// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/index/ui/GitStageTree.kt
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/TreeModelBuilder.java
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/DirectoryChangesGroupingPolicy.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/ChangesBrowserModuleNode.java
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/ChangesBrowserNodeRenderer.java
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/ChangesBrowserFilePathNode.kt (getTextPresentation)

//! The staging area's tree (`GitStageTree`): a node for each kind of change (staged, unstaged,
//! unmerged), and under it the files grouped as the default grouping does, by the project's
//! module and then by directory. A commit's changes in the log are grouped the same way
//! ([`commit_changes`]), and both trees draw their nodes with [`node_cell`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use jolt_git::{FileStatus, StatusRecord};
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::current_theme::{tree, window};
use jolt_ui::icons::nodes;

use crate::changes_comparator::compare_paths;

/// Untracked files over this many get a node of their own without the files
/// (`ChangesBrowserSpecificNode.MANY_FILES_LIMIT_DEFAULT`).
const MANY_FILES: usize = 1000;

/// `NodeKind`, in the order the tree shows them (`NodeKind.sortOrder`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Kind {
    Conflicted,
    Staged,
    Unstaged,
    Untracked,
    /// The default change list (`LocalChangeList.getDefaultName`), not one of `NodeKind`.
    Changes,
}

impl Kind {
    /// The node's text (`stage.tree.node.*`).
    pub(crate) fn text(self) -> &'static str {
        match self {
            Kind::Conflicted => "Unmerged",
            Kind::Staged => "Staged",
            Kind::Unstaged => "Unstaged",
            Kind::Untracked => "Untracked",
            Kind::Changes => "Changes",
        }
    }

    /// Whether a file belongs under this kind (`NodeKind.is`).
    fn matches(self, record: &StatusRecord) -> bool {
        match self {
            Kind::Staged => record.staged_status().is_some(),
            Kind::Unstaged => record.unstaged_status().is_some(),
            Kind::Conflicted => record.is_conflicted(),
            Kind::Untracked => record.is_untracked(),
            Kind::Changes => false,
        }
    }

    /// The status a file shows under this kind (`NodeKind.status`); untracked files have none
    /// (`FileStatus.UNKNOWN`).
    fn status(self, record: &StatusRecord) -> Option<FileStatus> {
        match self {
            Kind::Staged => record.staged_status(),
            Kind::Unstaged => record.unstaged_status(),
            Kind::Conflicted => Some(FileStatus::Conflict),
            Kind::Untracked | Kind::Changes => None,
        }
    }

    /// The path a renamed file came from, under this kind (`NodeKind.origPath`).
    fn orig_path(self, record: &StatusRecord) -> Option<PathBuf> {
        match self {
            Kind::Staged => record.staged_orig_path().map(Path::to_path_buf),
            Kind::Unstaged => record.unstaged_orig_path().map(Path::to_path_buf),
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
    Directory(Kind, PathBuf),
    /// A file under a kind (`GitFileStatusNode`), with the kind it is listed as: an untracked
    /// file is listed under "Unstaged" as untracked.
    File(Kind, Kind, PathBuf),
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
    pub path: PathBuf,
    pub status: Option<FileStatus>,
    pub orig_path: Option<PathBuf>,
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
    pub children: Vec<Node>,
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

    pub(crate) fn find(&self, id: &NodeId) -> Option<&Node> {
        if &self.id == id {
            return Some(self);
        }
        self.children.iter().find_map(|child| child.find(id))
    }
}

/// The tree's top level (`GitStateTreeModel.buildTreeModelSync`): "Staged" and "Unstaged" when
/// anything changed, "Unmerged" for conflicts and "Untracked" for too many untracked files to
/// list. `module` is the project's path in the repository and `name` its name.
pub(crate) fn build(records: &[StatusRecord], module: &Path, name: &str) -> Vec<Node> {
    let mut files: BTreeMap<Kind, Vec<FileEntry>> = BTreeMap::new();
    if !records.is_empty() {
        files.entry(Kind::Staged).or_default();
        files.entry(Kind::Unstaged).or_default();
    }
    let mut untracked = Vec::new();
    for record in records {
        for kind in [Kind::Staged, Kind::Unstaged, Kind::Conflicted, Kind::Untracked] {
            if !kind.matches(record) {
                continue;
            }
            let entry = FileEntry { kind, path: record.path.clone(), status: kind.status(record), orig_path: kind.orig_path(record) };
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
        nodes.push(Node {
            id: NodeId::Kind(Kind::Untracked),
            text: Kind::Untracked.text().into(),
            file: None,
            files: untracked.len(),
            children: Vec::new(),
            location: None,
        });
    } else if !untracked.is_empty() {
        files.entry(Kind::Unstaged).or_default().extend(untracked);
    }
    for (kind, entries) in files {
        let children = group(kind, entries, module, name, Grouping::default());
        let count = children.iter().map(|child| child.files).sum();
        nodes.push(Node { id: NodeId::Kind(kind), text: kind.text().into(), file: None, files: count, children, location: None });
    }
    nodes.sort_by_key(|node| node.id.kind());
    nodes
}

/// A commit's changes as `VcsLogChangesBrowser` shows them (`TreeModelBuilder.setChanges`): by
/// module and directory, with no kind node above them. Their ids take `Kind::Staged`, which only
/// keeps them apart from other trees' ids.
pub(crate) fn commit_changes(changes: &[jolt_git::Change], module: &Path, name: &str, grouping: Grouping) -> Vec<Node> {
    group(Kind::Staged, change_entries(Kind::Staged, changes), module, name, grouping)
}

/// The local changes as `LocalChangesBrowser` shows them (`TreeModelBuilder.setChangeLists`): under their change list,
/// the default one.
pub(crate) fn local_changes(changes: &[jolt_git::Change], module: &Path, name: &str) -> Vec<Node> {
    let kind = Kind::Changes;
    let children = group(kind, change_entries(kind, changes), module, name, Grouping::default());
    vec![Node { id: NodeId::Kind(kind), text: kind.text().into(), file: None, files: changes.len(), children, location: None }]
}

fn change_entries(kind: Kind, changes: &[jolt_git::Change]) -> Vec<FileEntry> {
    let entry = |change: &jolt_git::Change| FileEntry {
        kind,
        path: change.path.clone(),
        status: Some(change.status),
        orig_path: change.old_path.clone(),
    };
    changes.iter().map(entry).collect()
}

/// A node as `ChangesBrowserNodeRenderer` draws it: a kind in bold with its count, the module
/// with its count and its folder, a folder with its count, a file in its status color with the
/// icon given.
pub(crate) fn node_cell(
    node: &Node,
    file_icon: impl FnOnce(&Path) -> &'static str,
    row_height: f32,
    theme: &jolt_ui::Theme,
) -> ColoredCell {
    let grey = window::info_foreground(theme);
    let foreground = tree::foreground(theme);
    // `FontUtil.spaceAndThinSpace`.
    let thin_space = " \u{2009}";
    let count = if node.files > 0 && node.file.is_none() { format!("{thin_space}{}", files_count(node.files)) } else { String::new() };
    let cell = ColoredCell::new(row_height);
    match &node.id {
        NodeId::Kind(_) => cell.append(Fragment::bold(node.text.clone(), foreground)).append(Fragment::new(count, grey)),
        NodeId::Module(_) => cell
            .icon(nodes::MODULE)
            .append(Fragment::new(node.text.clone(), foreground))
            .append(Fragment::new(count, grey))
            .append(Fragment::new(format!("{thin_space}{}", node.text), grey)),
        NodeId::Directory(..) => {
            cell.icon(nodes::FOLDER).append(Fragment::new(node.text.clone(), foreground)).append(Fragment::new(count, grey))
        }
        NodeId::File(_, _, path) => {
            let status = node.file.as_ref().and_then(|file| file.status);
            let cell = cell.icon(file_icon(path)).append(Fragment::new(node.text.clone(), crate::commit_view::status_color(status, theme)));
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
/// `ChangesBrowserGitFileStatusNode`), or its name when it is a change (`ChangesBrowserChangeNode`,
/// a commit's changes: `files_by_name`). `module` is the module's folder from the root.
pub(crate) fn fill_search_texts(texts: &SearchTexts, nodes: &[Node], root: &Path, module: &Path, files_by_name: bool) {
    fn walk(
        nodes: &[Node],
        parent_dir: Option<&Path>,
        root: &Path,
        module: &Path,
        files_by_name: bool,
        out: &mut std::collections::HashMap<NodeId, String>,
    ) {
        let path_text = |path: &Path| match parent_dir.and_then(|parent| path.strip_prefix(parent).ok()) {
            Some(relative) => relative.display().to_string(),
            None => crate::project_widget::path_to_display(&root.join(path)),
        };
        for node in nodes {
            let (text, dir) = match &node.id {
                NodeId::Kind(kind) => (kind.text().to_owned(), None),
                NodeId::Module(_) => (node.text.clone(), Some(module)),
                NodeId::Directory(_, path) => (path_text(path), Some(path.as_path())),
                NodeId::File(_, _, path) => (if files_by_name { node.text.clone() } else { path_text(path) }, None),
            };
            out.insert(node.id.clone(), text);
            walk(&node.children, dir, root, module, files_by_name, out);
        }
    }
    let mut out = std::collections::HashMap::new();
    walk(nodes, None, root, module, files_by_name, &mut out);
    *texts.borrow_mut() = out;
}

/// `changes.nodetitle.changecount`.
pub(crate) fn files_count(count: usize) -> String {
    format!("{count} {}", if count == 1 { "file" } else { "files" })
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
/// module's own folder merged into it; others under folders from the repository root. Without
/// the module key every file goes under folders from the repository root; without the directory
/// key the files are listed flat, each with its folder (`VcsPresentablePath` from the single
/// root: the repository's name for its own files).
fn group(kind: Kind, entries: Vec<FileEntry>, module: &Path, name: &str, grouping: Grouping) -> Vec<Node> {
    let mut in_module = Vec::new();
    let mut outside = Vec::new();
    for entry in entries {
        let parent = entry.path.parent().unwrap_or(Path::new(""));
        if grouping.module && parent.starts_with(module) {
            in_module.push(entry);
        } else {
            outside.push(entry);
        }
    }
    let children = |entries: Vec<FileEntry>, base: &Path| {
        if grouping.directory {
            let mut folder = Folder::default();
            for entry in entries {
                let parent = entry.path.parent().unwrap_or(Path::new(""));
                folder.insert(&components(parent.strip_prefix(base).unwrap_or(parent)), entry);
            }
            folder_children(kind, folder, base)
        } else {
            flat_files(kind, entries, name)
        }
    };
    let mut nodes = Vec::new();
    if !in_module.is_empty() {
        let children = children(in_module, module);
        let files = children.iter().map(|child| child.files).sum();
        nodes.push(Node { id: NodeId::Module(kind), text: name.to_owned(), file: None, files, children, location: None });
    }
    nodes.extend(children(outside, Path::new("")));
    nodes
}

/// Files without directory nodes, ordered as `ChangesComparator` orders a flat list: by name,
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
    files.sort_by(|a, b| compare_paths(node_path(a), false, node_path(b), false, true));
    files
}

fn file_node(kind: Kind, entry: FileEntry) -> Node {
    Node {
        id: NodeId::File(kind, entry.kind, entry.path.clone()),
        text: entry.path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
        file: Some(entry),
        files: 1,
        children: Vec::new(),
        location: None,
    }
}

fn components(path: &Path) -> Vec<String> {
    path.components().map(|component| component.as_os_str().to_string_lossy().into_owned()).collect()
}

/// A folder's nodes, sorted (`ChangesBrowserNode.compareTo`: modules, then directories, then
/// files, each by name), a folder with nothing but one sub-folder merged with it
/// (`collapseDirectories`).
fn folder_children(kind: Kind, folder: Folder, path: &Path) -> Vec<Node> {
    let mut directories: Vec<Node> = folder
        .folders
        .into_iter()
        .map(|(name, mut sub)| {
            let mut text = name.clone();
            let mut sub_path = path.join(&name);
            while sub.files.is_empty() && sub.folders.len() == 1 {
                let (name, only) = sub.folders.pop_first().expect("one folder");
                text = format!("{text}/{name}");
                sub_path = sub_path.join(name);
                sub = only;
            }
            let children = folder_children(kind, sub, &sub_path);
            let files = children.iter().map(|child| child.files).sum();
            Node { id: NodeId::Directory(kind, sub_path), text, file: None, files, children, location: None }
        })
        .collect();
    directories.sort_by(|a, b| compare_paths(node_path(a), true, node_path(b), true, true));
    let mut files: Vec<Node> = folder.files.into_iter().map(|entry| file_node(kind, entry)).collect();
    files.sort_by(|a, b| compare_paths(node_path(a), false, node_path(b), false, true));
    directories.extend(files);
    directories
}

fn node_path(node: &Node) -> &Path {
    match &node.id {
        NodeId::Directory(_, path) | NodeId::File(_, _, path) => path,
        _ => Path::new(""),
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

pub(crate) fn find<'a>(nodes: &'a [Node], id: &NodeId) -> Option<&'a Node> {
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
            Kind::Conflicted | Kind::Changes => None,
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
        StatusRecord { index, work_tree, path: PathBuf::from(path), orig_path: None }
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
        let nodes = build(&records, Path::new(""), "gitdemo");
        let texts: Vec<(usize, String, usize)> =
            rows(&nodes, &|_| true).into_iter().map(|(node, depth)| (depth, node.text.clone(), node.files)).collect();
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
            (3, "a/b/c", 1),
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
        let todo = find(&nodes, &NodeId::File(Kind::Unstaged, Kind::Untracked, PathBuf::from("todo.txt"))).unwrap();
        assert_eq!(todo.file.as_ref().unwrap().status, None);
    }

    #[test]
    fn keeps_empty_kinds_and_files_outside_the_project() {
        let records = [record('M', ' ', "lib/x.rs"), record('M', ' ', "app/main.rs")];
        let nodes = build(&records, Path::new("app"), "app");
        let texts: Vec<String> = rows(&nodes, &|_| true).into_iter().map(|(node, _)| node.text.clone()).collect();
        assert_eq!(texts, ["Staged", "app", "main.rs", "lib", "x.rs", "Unstaged"]);
        assert!(build(&[], Path::new(""), "p").is_empty());
    }
}
