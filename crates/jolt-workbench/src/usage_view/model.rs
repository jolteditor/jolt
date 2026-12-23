// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/usageView-impl/src/com/intellij/usages/impl/UsageViewTreeModelBuilder.java
// - platform/usageView-impl/src/com/intellij/usages/impl/UsageNodeTreeBuilder.java
// - platform/usageView-impl/src/com/intellij/usages/impl/GroupNode.java
// - platform/usageView-impl/src/com/intellij/usages/impl/UsageGroupingRuleProviderImpl.java
// - platform/usageView-impl/src/com/intellij/usages/impl/rules/NonCodeUsageGroupingRule.java
// - platform/usageView-impl/src/com/intellij/usages/impl/rules/UsageScopeGroupingRule.java
// - platform/usageView-impl/src/com/intellij/usages/impl/rules/UsageTypeGroupingRule.java
// - platform/usageView-impl/src/com/intellij/usages/impl/rules/ModuleGroupingRule.java
// - platform/usageView-impl/src/com/intellij/usages/impl/rules/DirectoryGroupingRule.java
// - platform/usageView-impl/src/com/intellij/usages/impl/rules/DirectoryStructureGroupingRule.java
// - platform/usageView-impl/src/com/intellij/usages/impl/rules/FileGroupingRule.java
// - platform/usageView-impl/src/com/intellij/usages/impl/rules/MergeDuplicateLinesUsageRule.java

//! The usages found and the tree they are shown in: grouped by the rules that are on, in order,
//! those on a line merged.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use jolt_ui::tree::TreeNode;

use super::settings::ViewSettings;

/// A usage's text: its parts, and whether each is a match.
pub(crate) type Snippet = Vec<(String, bool)>;

/// `UsageType`, those plain text searches tell apart (`UsageTypeGroupingRule.getUsageType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum UsageKind {
    Unclassified,
    Comment,
    Literal,
}

impl UsageKind {
    /// UsageViewBundle `usage.type.unclassified`, `usage.type.comment` and
    /// `usage.type.string.constant`.
    pub fn text(self) -> &'static str {
        match self {
            Self::Unclassified => "Unclassified",
            Self::Comment => "Usage in comments",
            Self::Literal => "Usage in string constants",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Usage {
    /// Given by [`UsageModel::add`]; it stays while the tree is made again.
    pub id: usize,
    pub path: Arc<PathBuf>,
    /// The file's name among the project's (`UniqueVFilePathBuilder`).
    pub name: Arc<str>,
    pub line: usize,
    pub range: Range<usize>,
    pub kind: UsageKind,
    pub snippet: Snippet,
    /// The line's text with all its usages marked, for the first of several on a line.
    pub merged_snippet: Option<Snippet>,
    /// The row has the file's icon: a file found itself, not a text in it (`computeIcon`), or a
    /// language server's usage (`LspUsage`).
    pub file_icon: bool,
    pub excluded: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum NodeId {
    /// The targets' node, and a target under it.
    Targets,
    Target(usize),
    Group(u32),
    /// A row of usages, by the first one's id.
    Usage(usize),
}

/// What a group stands for (`UsageGroup`), in the order of the rules.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Group {
    /// `NonCodeUsageGroupingRule`: all the usages of a text search.
    Found,
    /// `UsageScopeGroupingRule`: whether outside test sources.
    Production,
    Kind(UsageKind),
    Module,
    Directory(PathBuf),
    File(Arc<PathBuf>),
}

#[derive(Debug)]
pub(crate) struct GroupNode {
    pub group: Group,
    pub parent: Option<u32>,
    pub children: Vec<NodeId>,
    /// The rows of usages in it (`getRecursiveUsageCount`).
    pub count: usize,
    /// Every row in it is excluded (`Node.isExcluded`).
    pub excluded: bool,
    /// The group's text (`getPresentableGroupText`).
    pub text: String,
}

/// Something found that has no text to be a usage (`PsiElement2UsageTargetAdapter`).
#[derive(Clone, Debug)]
pub(crate) struct Target {
    pub path: Arc<PathBuf>,
    /// Where in the file going to it leads.
    pub offset: usize,
    pub name: String,
    pub location: Option<String>,
    pub folder: bool,
    pub icon: &'static str,
}

/// What is under the targets' node.
#[derive(Debug, Default)]
pub(crate) enum Targets {
    /// The text searched for (`StringUsageTarget`), which can't be navigated to.
    #[default]
    Search,
    /// Results; without any there is no such node (`addTargetNodes`).
    Found(Vec<Target>),
}

/// The usages and their tree.
#[derive(Default)]
pub(crate) struct UsageModel {
    root: PathBuf,
    /// "Found occurrences in {scope}".
    found_text: String,
    targets: Targets,
    /// In their order: by file path, then place.
    usages: Vec<Usage>,
    next_id: usize,
    /// The groups' ids, which outlive the tree they were made for.
    ids: HashMap<(Option<u32>, Group), u32>,
    groups: HashMap<u32, GroupNode>,
    top: Vec<NodeId>,
    /// The usages of each row, by the first one's id, and the group it is in.
    rows: HashMap<usize, (Range<usize>, u32)>,
}

impl UsageModel {
    pub fn new(root: PathBuf, found_text: String, targets: Targets) -> Self {
        Self { root, found_text, targets, ..Self::default() }
    }

    pub fn add_targets(&mut self, more: Vec<Target>) {
        if let Targets::Found(targets) = &mut self.targets {
            targets.extend(more);
        }
    }

    /// The place of the one target a search has moved.
    pub fn move_target(&mut self, offset: usize) {
        if let Targets::Found(targets) = &mut self.targets
            && let [target] = &mut targets[..]
        {
            target.offset = offset;
        }
    }

    /// The targets found.
    pub fn targets(&self) -> &[Target] {
        match &self.targets {
            Targets::Search => &[],
            Targets::Found(targets) => targets,
        }
    }

    pub fn add(&mut self, usages: impl IntoIterator<Item = Usage>) {
        for mut usage in usages {
            usage.id = self.next_id;
            self.next_id += 1;
            self.usages.push(usage);
        }
        // `UsageViewImpl.USAGE_COMPARATOR_BY_FILE_AND_OFFSET`.
        self.usages.sort_by(|a, b| a.path.cmp(&b.path).then(a.range.start.cmp(&b.range.start)));
    }

    pub fn is_empty(&self) -> bool {
        self.usages.is_empty()
    }

    pub fn usages(&self) -> &[Usage] {
        &self.usages
    }

    pub fn group(&self, id: u32) -> Option<&GroupNode> {
        self.groups.get(&id)
    }

    /// The usages in a row.
    pub fn row(&self, id: usize) -> &[Usage] {
        self.rows.get(&id).and_then(|(range, _)| self.usages.get(range.clone())).unwrap_or_default()
    }

    pub fn is_excluded(&self, node: NodeId) -> bool {
        match node {
            NodeId::Group(id) => self.groups.get(&id).is_some_and(|group| group.excluded),
            NodeId::Usage(id) => self.row(id).first().is_some_and(|usage| usage.excluded),
            _ => false,
        }
    }

    /// The groups a usage is in, outermost first (`getActiveGroupingRules`).
    fn path_of(&self, usage: &Usage, settings: &ViewSettings) -> Vec<Group> {
        let mut path = vec![Group::Found];
        if settings.scope {
            path.push(Group::Production);
        }
        if settings.usage_type {
            path.push(Group::Kind(usage.kind));
        }
        let folder = usage.path.parent().unwrap_or(Path::new(""));
        let inside = folder.starts_with(&self.root);
        // The project is its only module.
        if settings.module && inside {
            path.push(Group::Module);
        }
        if settings.directory_structure {
            let folders = folder.ancestors().take_while(|folder| *folder != self.root);
            let mut folders: Vec<_> = folders.map(|folder| Group::Directory(folder.to_path_buf())).collect();
            folders.reverse();
            path.extend(folders);
        } else if settings.package {
            path.push(Group::Directory(folder.to_path_buf()));
        }
        path.push(Group::File(usage.path.clone()));
        path
    }

    fn text_of(&self, group: &Group, usage: &Usage, settings: &ViewSettings) -> String {
        let name = |path: &Path| path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned());
        match group {
            Group::Found => self.found_text.clone(),
            // UsageViewBundle `list.item.production`.
            Group::Production => "Production".to_owned(),
            Group::Kind(kind) => kind.text().to_owned(),
            Group::Module => name(&self.root),
            Group::Directory(folder) if settings.directory_structure => name(folder),
            // `DirectoryGroup.getPresentableGroupText`: nothing for the project's own folder.
            Group::Directory(folder) => folder.strip_prefix(&self.root).unwrap_or(folder).display().to_string(),
            // `UsageGroupingRuleProviderImpl`: with the folders above it, the plain name will do.
            Group::File(path) if settings.package || settings.directory_structure => name(path),
            Group::File(_) => usage.name.to_string(),
        }
    }

    /// `GroupNode`'s order: by the rule, then the groups' own (`UsageGroup.compareTo`), the usages
    /// after the groups.
    fn compare(&self, a: NodeId, b: NodeId) -> Ordering {
        let rank = |group: &Group| match group {
            Group::Found => 0,
            Group::Production => 1,
            Group::Kind(_) => 2,
            Group::Module => 3,
            Group::Directory(_) => 4,
            Group::File(_) => 5,
        };
        let (NodeId::Group(a), NodeId::Group(b)) = (a, b) else {
            return matches!(a, NodeId::Usage(_)).cmp(&matches!(b, NodeId::Usage(_)));
        };
        let (a, b) = (&self.groups[&a], &self.groups[&b]);
        rank(&a.group).cmp(&rank(&b.group)).then_with(|| match (&a.group, &b.group) {
            (Group::Kind(_), Group::Kind(_)) => a.text.cmp(&b.text),
            (Group::File(first), Group::File(second)) => compare_ignoring_case(&a.text, &b.text).then_with(|| first.cmp(second)),
            _ => compare_ignoring_case(&a.text, &b.text),
        })
    }

    /// Makes the tree anew: `merge` puts the usages on a line in one row.
    pub fn rebuild(&mut self, settings: &ViewSettings, merge: bool) {
        self.groups.clear();
        self.rows.clear();
        self.top.clear();
        let mut start = 0;
        let mut last: Option<(usize, u32)> = None;
        while start < self.usages.len() {
            let first = &self.usages[start];
            let same_line = |other: &Usage| merge && other.line == first.line && other.path == first.path;
            let end = start + 1 + self.usages[start + 1..].iter().take_while(|other| same_line(other)).count();
            // The usages of a file mostly go to one group.
            let parent = match last {
                Some((at, group)) if self.usages[at].path == first.path && self.usages[at].kind == first.kind => group,
                _ => self.group_for(start, settings),
            };
            last = Some((start, parent));
            let id = self.usages[start].id;
            self.rows.insert(id, (start..end, parent));
            if let Some(group) = self.groups.get_mut(&parent) {
                group.children.push(NodeId::Usage(id));
            }
            start = end;
        }
        let mut top = std::mem::take(&mut self.top);
        top.sort_by(|a, b| self.compare(*a, *b));
        self.top = top;
        let ids: Vec<u32> = self.groups.keys().copied().collect();
        for id in ids {
            let mut children = std::mem::take(&mut self.groups.get_mut(&id).unwrap().children);
            // Stable: the usages keep their order.
            children.sort_by(|a, b| self.compare(*a, *b));
            self.groups.get_mut(&id).unwrap().children = children;
        }
        self.update_groups();
    }

    /// The innermost group for the usage at `index`, made with those above it.
    fn group_for(&mut self, index: usize, settings: &ViewSettings) -> u32 {
        let mut parent = None;
        for group in self.path_of(&self.usages[index], settings) {
            let next = self.ids.len() as u32;
            let id = *self.ids.entry((parent, group.clone())).or_insert(next);
            if !self.groups.contains_key(&id) {
                let text = self.text_of(&group, &self.usages[index], settings);
                self.groups.insert(id, GroupNode { group, parent, children: Vec::new(), count: 0, excluded: false, text });
                match parent.and_then(|parent| self.groups.get_mut(&parent)) {
                    Some(parent) => parent.children.push(NodeId::Group(id)),
                    None => self.top.push(NodeId::Group(id)),
                }
            }
            parent = Some(id);
        }
        parent.expect("every usage is in a file's group")
    }

    /// The groups' counts and whether they are excluded, from their rows.
    fn update_groups(&mut self) {
        let mut counts: HashMap<u32, (usize, usize)> = HashMap::new();
        for (range, parent) in self.rows.values() {
            let excluded = usize::from(self.usages[range.start].excluded);
            let mut group = Some(*parent);
            while let Some(id) = group {
                let entry = counts.entry(id).or_default();
                *entry = (entry.0 + 1, entry.1 + excluded);
                group = self.groups[&id].parent;
            }
        }
        for (id, (count, excluded)) in counts {
            let group = self.groups.get_mut(&id).unwrap();
            (group.count, group.excluded) = (count, excluded == count);
        }
    }

    pub fn roots(&self) -> Vec<TreeNode<NodeId>> {
        // `addTargetNodes`: the targets first.
        let count = match &self.targets {
            Targets::Search => 1,
            Targets::Found(targets) => targets.len(),
        };
        let targets = (0..count).map(|index| TreeNode::leaf(NodeId::Target(index))).collect();
        let targets = (count > 0).then(|| TreeNode::branch(NodeId::Targets, targets));
        targets.into_iter().chain(self.top.iter().map(|id| self.node(*id))).collect()
    }

    fn node(&self, id: NodeId) -> TreeNode<NodeId> {
        match id {
            NodeId::Group(group) => TreeNode::branch(id, self.groups[&group].children.iter().map(|child| self.node(*child)).collect()),
            _ => TreeNode::leaf(id),
        }
    }

    pub fn group_ids(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.groups.keys().map(|id| NodeId::Group(*id))
    }

    /// The nodes above `node`, the nearest first.
    pub fn ancestors(&self, node: NodeId) -> Vec<NodeId> {
        let mut parent = match node {
            NodeId::Usage(id) => self.rows.get(&id).map(|(_, group)| *group),
            NodeId::Group(id) => self.groups.get(&id).and_then(|group| group.parent),
            NodeId::Target(_) => return vec![NodeId::Targets],
            NodeId::Targets => None,
        };
        let mut ancestors = Vec::new();
        while let Some(id) = parent {
            ancestors.push(NodeId::Group(id));
            parent = self.groups[&id].parent;
        }
        ancestors
    }

    /// The rows under `nodes`, in the tree's order, each once.
    pub fn rows_under(&self, nodes: impl IntoIterator<Item = NodeId>) -> Vec<usize> {
        fn collect(model: &UsageModel, node: NodeId, seen: &mut HashSet<usize>, rows: &mut Vec<usize>) {
            match node {
                NodeId::Usage(id) if model.rows.contains_key(&id) => {
                    if seen.insert(id) {
                        rows.push(id);
                    }
                }
                NodeId::Group(id) => {
                    for child in model.groups.get(&id).map(|group| group.children.as_slice()).unwrap_or_default() {
                        collect(model, *child, seen, rows);
                    }
                }
                _ => {}
            }
        }
        let (mut seen, mut rows) = (HashSet::new(), Vec::new());
        for node in nodes {
            collect(self, node, &mut seen, &mut rows);
        }
        rows
    }

    pub fn all_rows(&self) -> Vec<usize> {
        self.rows_under(self.top.iter().copied())
    }

    /// The first row, in the first group of each (`getFirstUsage`... down to a usage).
    pub fn first_row(&self) -> Option<usize> {
        self.all_rows().first().copied()
    }

    /// The usage that isn't excluded, or the target found, after or before `node` in the tree's order
    /// (`OccurenceNavigatorSupport`: a leaf that can be navigated to).
    pub fn beside(&self, node: Option<NodeId>, forward: bool) -> Option<NodeId> {
        let mut order = vec![NodeId::Targets];
        order.extend((0..self.targets().len()).map(NodeId::Target));
        fn preorder(model: &UsageModel, nodes: &[NodeId], order: &mut Vec<NodeId>) {
            for node in nodes {
                order.push(*node);
                if let NodeId::Group(id) = node {
                    preorder(model, &model.groups[id].children, order);
                }
            }
        }
        preorder(self, &self.top, &mut order);
        let at = node.and_then(|node| order.iter().position(|other| *other == node));
        let occurrence = |node: &&NodeId| match node {
            NodeId::Usage(_) => !self.is_excluded(**node),
            NodeId::Target(_) => true,
            _ => false,
        };
        let found = if forward {
            order[at.map_or(0, |at| at + 1)..].iter().find(occurrence)
        } else {
            order[..at.unwrap_or(0)].iter().rev().find(occurrence)
        };
        found.copied()
    }

    /// Excludes, or includes, the rows (`ExcludeActionHandler`).
    pub fn set_excluded(&mut self, rows: &[usize], excluded: bool) {
        for row in rows {
            let Some((range, _)) = self.rows.get(row) else { continue };
            for usage in &mut self.usages[range.clone()] {
                usage.excluded = excluded;
            }
        }
        self.update_groups();
    }

    /// Takes usages out (`removeUsages`); the tree is to be made again.
    pub fn remove(&mut self, ids: &HashSet<usize>) {
        self.usages.retain(|usage| !ids.contains(&usage.id));
        self.rows.clear();
    }

    /// The document of `path` changed: `update` moves the file's usages, all at once; those it
    /// gives no place are gone.
    pub fn update_file(&mut self, path: &Path, update: impl FnOnce(&mut Vec<Usage>)) {
        let start = self.usages.partition_point(|usage| usage.path.as_path() < path);
        let count = self.usages[start..].iter().take_while(|usage| usage.path.as_path() == path).count();
        let mut usages: Vec<_> = self.usages.drain(start..start + count).collect();
        update(&mut usages);
        self.usages.splice(start..start, usages);
        self.rows.clear();
    }
}

/// `String.compareToIgnoreCase`.
fn compare_ignoring_case(a: &str, b: &str) -> Ordering {
    let fold = |text: &str| text.chars().flat_map(char::to_uppercase).flat_map(char::to_lowercase).collect::<String>();
    fold(a).cmp(&fold(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(path: &str, line: usize, start: usize, kind: UsageKind) -> Usage {
        let path = PathBuf::from("/p").join(path);
        Usage {
            id: 0,
            name: path.file_name().unwrap().to_string_lossy().into(),
            path: Arc::new(path),
            line,
            range: start..start + 1,
            kind,
            snippet: Vec::new(),
            merged_snippet: None,
            file_icon: false,
            excluded: false,
        }
    }

    fn model(settings: &ViewSettings, merge: bool) -> UsageModel {
        let mut model = UsageModel::new("/p".into(), "Found occurrences in Project".into(), Targets::Search);
        model.add([
            usage("src/b.rs", 3, 30, UsageKind::Unclassified),
            usage("src/b.rs", 1, 10, UsageKind::Unclassified),
            usage("src/b.rs", 1, 14, UsageKind::Unclassified),
            usage("src/A.rs", 1, 5, UsageKind::Comment),
            usage("src/deep/c.rs", 2, 5, UsageKind::Unclassified),
            usage("top.rs", 0, 0, UsageKind::Unclassified),
        ]);
        model.rebuild(settings, merge);
        model
    }

    fn dump(model: &UsageModel) -> Vec<String> {
        fn walk(model: &UsageModel, nodes: &[NodeId], depth: usize, lines: &mut Vec<String>) {
            for node in nodes {
                let indent = " ".repeat(depth);
                match node {
                    NodeId::Group(id) => {
                        let group = model.group(*id).unwrap();
                        let mark = if group.excluded { "-" } else { "" };
                        lines.push(format!("{indent}{mark}{} {}", group.text, group.count));
                        walk(model, &group.children, depth + 1, lines);
                    }
                    NodeId::Usage(id) => {
                        let mark = if model.is_excluded(*node) { "-" } else { "" };
                        lines.push(format!("{indent}{mark}{}", model.row(*id)[0].line));
                    }
                    _ => {}
                }
            }
        }
        let mut lines = Vec::new();
        walk(model, &model.top, 0, &mut lines);
        lines
    }

    #[test]
    fn groups_by_the_default_rules() {
        let model = model(&ViewSettings::default(), true);
        assert_eq!(
            dump(&model),
            [
                "Found occurrences in Project 5",
                " Unclassified 4",
                "  p 4",
                "    1",
                "    top.rs 1",
                "     0",
                "   src 2",
                "    b.rs 2",
                "     1",
                "     3",
                "   src/deep 1",
                "    c.rs 1",
                "     2",
                " Usage in comments 1",
                "  p 1",
                "   src 1",
                "    A.rs 1",
                "     1",
            ]
        );
    }
    #[test]
    fn groups_by_folders_and_leaves_groups_out() {
        let settings = ViewSettings { usage_type: false, module: false, package: false, directory_structure: true, ..Default::default() };
        let model = model(&settings, false);
        assert_eq!(
            dump(&model),
            [
                "Found occurrences in Project 6",
                " src 5",
                "  deep 1",
                "   c.rs 1",
                "    2",
                "  A.rs 1",
                "   1",
                "  b.rs 3",
                "   1",
                "   1",
                "   3",
                " top.rs 1",
                "  0",
            ]
        );
    }

    #[test]
    fn excludes_removes_and_steps() {
        let settings = ViewSettings { usage_type: false, module: false, package: false, ..Default::default() };
        let mut model = model(&settings, true);
        let rows = model.all_rows();
        // A.rs, b.rs (two rows), c.rs, top.rs.
        assert_eq!(rows.len(), 5);
        assert_eq!(model.row(rows[1]).len(), 2);
        let file = model.ancestors(NodeId::Usage(rows[1]))[0];
        model.set_excluded(&model.rows_under([file]), true);
        assert!(model.is_excluded(file) && model.is_excluded(NodeId::Usage(rows[2])));
        assert!(!model.is_excluded(model.ancestors(file)[0]));
        assert_eq!(model.beside(Some(NodeId::Usage(rows[0])), true), Some(NodeId::Usage(rows[3])));
        assert_eq!(model.beside(Some(NodeId::Usage(rows[3])), false), Some(NodeId::Usage(rows[0])));
        assert_eq!(model.beside(Some(NodeId::Usage(rows[4])), true), None);
        // The ids stay as the tree is made again.
        let removed = model.row(rows[1]).iter().map(|usage| usage.id).collect();
        model.remove(&removed);
        model.rebuild(&settings, true);
        assert_eq!(model.ancestors(NodeId::Usage(rows[2]))[0], file);
        assert_eq!(model.all_rows(), [rows[0], rows[2], rows[3], rows[4]]);
    }
}
