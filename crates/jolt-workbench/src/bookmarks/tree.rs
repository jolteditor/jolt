// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/bookmarks/src/com/intellij/ide/bookmark/ui/tree/BookmarkNode.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/ui/tree/BookmarksTreeStructure.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/ui/tree/FileNode.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/ui/tree/FolderNode.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/ui/tree/GroupNode.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/ui/tree/LineNode.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/ui/tree/RootNode.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/ui/tree/extensions.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/providers/InvalidNode.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/providers/LineBookmarkProvider.kt (prepareGroup)

//! The rows of the Bookmarks tool window and of its popups: the lists, their bookmarks, and what is in a bookmarked folder.

use std::collections::{HashMap, HashSet};

use gpui::{App, Entity, Hsla, WeakEntity};
use jolt_ui::ActiveTheme as _;
use jolt_ui::bookmark_icon::{BookmarkIcon, BookmarkIconSize};
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::current_theme::{tree as tree_theme, window as window_theme};
use jolt_ui::icons::nodes;
use jolt_ui::tree::TreeNode;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use super::manager::{BUNDLE, BookmarksManager};
use super::model::{Bookmark, GroupId, Occurrence};
use crate::editor_area::EditorArea;
use crate::main_menu::message;
use crate::project_files::{Entry, Folders};
use crate::project_view::{file_cell, file_color, scratch_dir};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum NodeId {
    Group(GroupId),
    /// A bookmark of a list, or the file that holds lines of it without being bookmarked itself.
    Bookmark(GroupId, Bookmark),
    /// A file or folder somewhere in the bookmarked `folder`.
    Child {
        group: GroupId,
        folder: MachinePathBuf,
        path: MachinePathBuf,
        is_dir: bool,
    },
}

impl NodeId {
    pub fn group(&self) -> GroupId {
        match self {
            Self::Group(group) | Self::Bookmark(group, _) | Self::Child { group, .. } => *group,
        }
    }

    pub fn bookmark(&self) -> Option<&Bookmark> {
        match self {
            Self::Bookmark(_, bookmark) => Some(bookmark),
            _ => None,
        }
    }

    /// `bookmarkOccurrence`.
    pub fn occurrence(&self) -> Option<Occurrence> {
        Some(Occurrence { group: self.group(), bookmark: self.bookmark()?.clone() })
    }

    /// `asVirtualFile`: a bookmark whose file or line is gone has none.
    pub fn file(&self) -> Option<&MachinePath> {
        match self {
            Self::Group(_) | Self::Bookmark(_, Bookmark::Invalid(_)) => None,
            Self::Bookmark(_, bookmark) => Some(MachinePath::new(bookmark.path())),
            Self::Child { path, .. } => Some(path),
        }
    }
}

/// A row's cell, and how many of its fragments are its main text: those before the first gray one (`NodeRenderer`).
pub(super) struct Row {
    pub cell: ColoredCell,
    pub main: usize,
}

/// What the rows are made from.
#[derive(Clone)]
pub(super) struct Rows {
    pub root: MachinePathBuf,
    pub manager: Entity<BookmarksManager>,
    pub area: WeakEntity<EditorArea>,
    /// In a popup, which has only lines.
    pub is_popup: bool,
}

type Sorted<'a> = &'a dyn Fn(&mut Vec<&Entry>);

/// What is known of the folders, and those that would have to be.
pub(super) struct Known<'a> {
    pub folders: &'a Folders,
    pub missing: &'a mut HashSet<MachinePathBuf>,
}

impl Known<'_> {
    /// What `folders` tell of a path, unless its folder is missing.
    fn of(&mut self, path: &MachinePath, told: fn(&Folders, &MachinePath) -> Option<bool>) -> bool {
        let told = told(self.folders, path);
        if told.is_none() {
            self.missing.insert(path.parent().unwrap_or(path).to_owned());
        }
        told.unwrap_or_default()
    }
}

impl Rows {
    /// Whether the lines of a file are below it (`groupLineBookmarks.isSelected`).
    pub fn groups_lines(&self, cx: &App) -> bool {
        !self.is_popup && self.manager.read(cx).bookmarks().view.group_line_bookmarks
    }

    /// `RootNode.getChildren`. `sort` puts in order what is in an expanded folder.
    pub fn nodes(&self, expanded: &HashSet<NodeId>, sort: Sorted, known: &mut Known, cx: &App) -> Vec<TreeNode<NodeId>> {
        let model = self.manager.read(cx).bookmarks();
        let shown = |bookmark: &Bookmark| !self.is_popup || bookmark.is_line();
        let groups = model.groups().iter().filter(|group| !self.is_popup || group.bookmarks().iter().any(Bookmark::is_line));
        let nodes = groups.map(|group| {
            let bookmarks = group.bookmarks().into_iter().filter(shown).collect();
            let children = if self.groups_lines(cx) { below_files(group.id, bookmarks, known) } else { flat(group.id, bookmarks) };
            TreeNode::branch(NodeId::Group(group.id), children)
        });
        let mut nodes: Vec<_> = nodes.collect();
        if self.is_popup {
            if let [only] = nodes.as_mut_slice() {
                return std::mem::take(&mut only.children);
            }
        } else {
            for node in nodes.iter_mut().flat_map(|group| &mut group.children) {
                fill_folder(node, expanded, sort, known);
            }
        }
        for node in &mut nodes {
            node.leaf = node.children.is_empty();
        }
        nodes
    }

    /// What `BookmarkNode`s and the others show. A `height` of 0 only measures it.
    pub fn row(&self, id: &NodeId, height: f32, cx: &App) -> Row {
        let theme = cx.theme();
        let foreground = tree_theme::foreground(theme);
        // `SimpleTextAttributes.GRAYED_ATTRIBUTES`.
        let gray = window_theme::info_foreground(theme);
        let model = self.manager.read(cx).bookmarks();
        match id {
            NodeId::Group(id) => {
                let cell = ColoredCell::new(height).icon("expui/bookmarks/bookmarksList.svg");
                let name = model.group(*id).map(|group| group.name.clone()).unwrap_or_default();
                let cell = if model.default_group() == Some(*id) {
                    let default = message(BUNDLE, "default.group.marker", &[], cx);
                    cell.append(Fragment::bold(format!("{name}  "), foreground)).append(Fragment::new(default, gray))
                } else {
                    cell.append(Fragment::new(name, foreground))
                };
                Row { cell, main: 1 }
            }
            NodeId::Child { path, is_dir, .. } => {
                let cell = self.file_cell(path, *is_dir, height, cx);
                Row { cell: cell.append(Fragment::new(file_name(path), file_color(path, !is_dir, cx))), main: 1 }
            }
            NodeId::Bookmark(group, bookmark) => {
                let sign = model.kind(bookmark).unwrap_or_default().mnemonic();
                let description = model.description(*group, bookmark).filter(|text| !text.trim().is_empty());
                let icon = BookmarkIcon::new(sign, BookmarkIconSize::Regular);
                let (cell, name, location) = match bookmark {
                    Bookmark::File(path) => {
                        let is_scratches = scratch_dir().as_ref() == Some(path);
                        let cell = self.file_cell(path, height != 0. && self.is_folder(path, cx), height, cx);
                        let cell = if sign.is_some() { cell.bookmark(icon) } else { cell };
                        let name = if is_scratches { SCRATCHES.to_owned() } else { file_name(path) };
                        (cell, name, self.location(path).filter(|_| !is_scratches))
                    }
                    Bookmark::Line(line) => {
                        let cell = ColoredCell::new(height).bookmark(icon);
                        if self.groups_lines(cx) {
                            let cell = cell.append(Fragment::new(format!("{}: ", line.line + 1), gray));
                            let described = description.into_iter().fold(cell, |cell, text| cell.append(Fragment::new(text, foreground)));
                            return Row { cell: described, main: 0 };
                        }
                        (cell, file_name(&line.path), self.location(&line.path))
                    }
                    Bookmark::Invalid(invalid) => {
                        let folder = invalid.path.parent().map(|folder| format!("file://{}", folder.display()));
                        (ColoredCell::new(height).bookmark(icon.desaturated(true)), file_name(&invalid.path), folder)
                    }
                };
                let line = match bookmark {
                    Bookmark::File(_) => None,
                    Bookmark::Line(line) => Some(line.line),
                    Bookmark::Invalid(invalid) => invalid.line,
                };
                let is_valid = !matches!(bookmark, Bookmark::Invalid(_));
                let main_color = if is_valid { foreground } else { gray };
                let mut fragments = Vec::new();
                match &description {
                    None => fragments.push(Fragment::new(name, main_color)),
                    Some(description) => {
                        fragments.push(Fragment::new(format!("{description}  "), main_color));
                        fragments.push(Fragment::new(name, gray));
                    }
                }
                fragments.extend(line.map(|line| Fragment::new(format!(" :{}", line + 1), gray)));
                let location =
                    location.map(|location| if description.is_some() { format!("  ({location})") } else { format!("  {location}") });
                fragments.extend(location.map(|location| Fragment::new(location, gray)));
                Row { cell: fragments.into_iter().fold(cell, ColoredCell::append), main: usize::from(is_valid) }
            }
        }
    }

    /// What the speed search looks in (the presentable text).
    pub fn search_text(&self, id: &NodeId, cx: &App) -> String {
        let model = self.manager.read(cx).bookmarks();
        match id {
            NodeId::Group(group) => model.group(*group).map(|group| group.name.clone()).unwrap_or_default(),
            NodeId::Child { path, .. } => file_name(path),
            NodeId::Bookmark(group, bookmark) => {
                let description = model.description(*group, bookmark).filter(|text| !text.trim().is_empty());
                match description {
                    description if bookmark.as_line().is_some() && self.groups_lines(cx) => description.unwrap_or_default(),
                    Some(description) => format!("{description} {}", file_name(bookmark.path())),
                    None => file_name(bookmark.path()),
                }
            }
        }
    }

    /// The color of a file outside the project (`FilePresentationService.getFileBackgroundColor`).
    pub fn background(&self, id: &NodeId, cx: &App) -> Option<Hsla> {
        let (area, path) = (self.area.upgrade()?, id.file()?);
        area.read(cx).is_path_non_project(path).then(|| crate::project_view::non_project_color(cx))
    }

    fn file_cell(&self, path: &MachinePath, is_dir: bool, height: f32, cx: &App) -> ColoredCell {
        if path == self.root {
            // The module's folder.
            return ColoredCell::new(height).icon(nodes::MODULE);
        }
        file_cell(path, !is_dir, &self.folders(cx), height)
    }

    fn folders(&self, cx: &App) -> Folders {
        self.area.upgrade().map(|area| area.read(cx).project_files().read(cx).folders().clone()).unwrap_or_default()
    }

    /// Whether a bookmark's file is a folder.
    pub fn is_folder(&self, path: &MachinePath, cx: &App) -> bool {
        self.folders(cx).is_folder(path) == Some(true)
    }

    /// Where a file is (`getRelativePath` of its folder): in the project, or from the user's home.
    fn location(&self, path: &MachinePath) -> Option<String> {
        let folder = path.parent()?;
        if path != self.root
            && let Ok(relative) = folder.strip_prefix(&self.root)
        {
            return Some(relative.display().to_string()).filter(|relative| !relative.is_empty());
        }
        if scratch_dir().as_deref() == Some(folder) {
            return Some(SCRATCHES.to_owned());
        }
        Some(crate::project_widget::path_to_display(folder))
    }
}

/// LangBundle `root.type.scratches`.
const SCRATCHES: &str = "Scratches";

/// `VirtualFile.getPresentableName`.
fn file_name(path: &MachinePath) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned())
}

fn flat(group: GroupId, bookmarks: Vec<Bookmark>) -> Vec<TreeNode<NodeId>> {
    bookmarks.into_iter().map(|bookmark| TreeNode::leaf(NodeId::Bookmark(group, bookmark))).collect()
}

/// `LineBookmarkProvider.prepareGroup`: lines go below their file, where the first of them or the file itself is.
fn below_files(group: GroupId, bookmarks: Vec<Bookmark>, known: &mut Known) -> Vec<TreeNode<NodeId>> {
    if !bookmarks.iter().any(|bookmark| !matches!(bookmark, Bookmark::File(_))) {
        return flat(group, bookmarks);
    }
    let mut files: HashMap<MachinePathBuf, usize> = HashMap::new();
    let mut nodes: Vec<TreeNode<NodeId>> = Vec::new();
    for bookmark in bookmarks {
        let path = bookmark.path().to_path_buf();
        let is_below = match &bookmark {
            Bookmark::File(_) => false,
            Bookmark::Line(_) => true,
            Bookmark::Invalid(_) => known.of(&path, Folders::exists),
        };
        if !is_below && matches!(bookmark, Bookmark::Invalid(_)) {
            nodes.push(TreeNode::leaf(NodeId::Bookmark(group, bookmark)));
            continue;
        }
        let index = *files.entry(path.clone()).or_insert_with(|| {
            nodes.push(TreeNode::leaf(NodeId::Bookmark(group, Bookmark::File(path))));
            nodes.len() - 1
        });
        if is_below {
            nodes[index].leaf = false;
            nodes[index].children.push(TreeNode::leaf(NodeId::Bookmark(group, bookmark)));
        }
    }
    nodes
}

/// The files and folders in a bookmarked folder, as far as it is expanded (`computeDirectoryChildren`).
fn fill_folder(node: &mut TreeNode<NodeId>, expanded: &HashSet<NodeId>, sort: Sorted, known: &mut Known) {
    let (group, folder, path) = match &node.id {
        NodeId::Bookmark(group, Bookmark::File(path)) if known.of(path, Folders::is_folder) => (*group, path.clone(), path.clone()),
        NodeId::Child { group, folder, path, is_dir: true } => (*group, folder.clone(), path.clone()),
        _ => return,
    };
    let folders = known.folders;
    let Some(listing) = folders.get(&path) else {
        let is_empty = folders
            .entry(&path)
            .and_then(|entry| entry.contents)
            .is_some_and(|contents| contents.all == jolt_protocol::FolderAmount::Nothing);
        node.leaf = is_empty;
        if !is_empty && expanded.contains(&node.id) {
            known.missing.insert(path);
        }
        return;
    };
    let mut entries: Vec<_> = listing.entries.iter().collect();
    node.leaf = entries.is_empty();
    if node.leaf || !expanded.contains(&node.id) {
        return;
    }
    sort(&mut entries);
    let children = entries.into_iter().map(|entry| {
        let (path, is_dir) = (entry.path.clone(), entry.is_folder);
        let mut child = TreeNode::leaf(NodeId::Child { group, folder: folder.clone(), path, is_dir });
        fill_folder(&mut child, expanded, sort, known);
        child
    });
    node.children = children.collect();
}

#[cfg(test)]
mod tests {
    use super::super::model::{Bookmarks, InvalidBookmark};
    use super::*;

    fn shape(nodes: &[TreeNode<NodeId>]) -> Vec<String> {
        let name = |node: &TreeNode<NodeId>| match &node.id {
            NodeId::Bookmark(_, Bookmark::File(path)) => file_name(path),
            NodeId::Bookmark(_, Bookmark::Line(line)) => line.line.to_string(),
            NodeId::Bookmark(_, Bookmark::Invalid(_)) => "gone".into(),
            _ => "?".into(),
        };
        let one = |node: &TreeNode<NodeId>| {
            if node.leaf { name(node) } else { format!("{}({})", name(node), node.children.iter().map(name).collect::<Vec<_>>().join(" ")) }
        };
        nodes.iter().map(one).collect()
    }

    #[test]
    fn lines_go_below_their_file() {
        let group = Bookmarks::new("p").add_group("t", true).unwrap();
        let gone = |path: &str| {
            let path = path.into();
            Bookmark::Invalid(InvalidBookmark { path, line: Some(9), expected_text: None, memorial_key: None, is_memorial: false })
        };
        let here = std::env::current_exe().unwrap();
        let of_here = Folders::of_test(MachinePath::new(here.parent().unwrap()), &[&file_name(MachinePath::new(&here))]);
        let folders = Folders::of_test(MachinePath::new("/no/such"), &[]).and(of_here);
        let below = |list| below_files(group, list, &mut Known { folders: &folders, missing: &mut HashSet::new() });
        let file = Bookmark::File;
        let list = vec![
            file("/p/z".into()),
            Bookmark::line("/p/a", 7),
            file("/p/b".into()),
            Bookmark::line("/p/b", 2),
            gone("/no/such/file"),
            Bookmark::line("/p/a", 3),
            file("/p/a".into()),
            gone(here.to_str().unwrap()),
        ];
        let here = format!("{}(gone)", file_name(MachinePath::new(&here)));
        assert_eq!(shape(&below(list)), ["z", "a(7 3)", "b(2)", "gone", here.as_str()]);
        // Without lines each stays by itself.
        assert_eq!(shape(&below(vec![file("/p/b".into()), file("/p/a".into())])), ["b", "a"]);
    }
}
