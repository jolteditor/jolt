// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/navbar/backend/src/impl/DefaultNavBarItem.kt
// - platform/navbar/backend/src/impl/DefaultNavBarItemProvider.kt
// - platform/navbar/backend/src/impl/compatibilityImpl.kt
// - platform/navbar/frontend/src/vm/impl/NavBarVmImpl.kt (autoExpand)
// - platform/platform-impl/src/com/intellij/ide/navigationToolbar/DefaultNavBarExtension.java
// - platform/lsp-impl/src/impl/features/documentSymbol/LspNavBarModelExtension.kt
// - platform/lang-impl/src/com/intellij/ide/scratch/ScratchFileServiceImpl.java (NavBarExtension)

//! What the navigation bar shows: folders, files and what a file declares.

use std::rc::Rc;
use std::sync::Arc;

use gpui::SharedString;
use jolt_git::{FolderEntry, FolderEntryKind};
use jolt_lsp::FileSymbol;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::project_files::Reader;
use crate::repository_browser::BrowsedCommit;
use crate::structure::{Key, Nodes};

/// What a file declares, each symbol with what names it after an edit too.
pub(crate) struct Members {
    nodes: Nodes,
    keys: Vec<Key>,
}

impl Members {
    pub fn new(symbols: Vec<FileSymbol>) -> Rc<Self> {
        let nodes = Nodes::new(symbols);
        let keys = nodes.keys();
        Rc::new(Self { nodes, keys })
    }

    fn items(self: &Rc<Self>, path: &MachinePath, ids: &[usize]) -> Vec<Item> {
        ids.iter().map(|&id| Item::Symbol { path: path.to_owned(), members: self.clone(), id }).collect()
    }

    /// The symbols around `offset`, outermost first (`LspNavBarModelExtension.getLeafElement` and its parents).
    fn around(self: &Rc<Self>, path: &MachinePath, offset: usize) -> Vec<Item> {
        let Some(innermost) = self.nodes.around(offset) else { return Vec::new() };
        let mut ids: Vec<usize> = self.nodes.ancestors(innermost).collect();
        ids.reverse();
        self.items(path, &ids)
    }
}

/// An item of the bar or of a popup (`NavBarItem`).
#[derive(Clone)]
pub(crate) enum Item {
    Folder(MachinePathBuf),
    File {
        path: MachinePathBuf,
        icon: &'static str,
        /// Not a file on the disk (a revision's): it is in no folder.
        local: bool,
    },
    Symbol {
        path: MachinePathBuf,
        members: Rc<Members>,
        id: usize,
    },
    /// A file as a commit has it, in the editor.
    Revision(Rc<RevisionItem>),
    /// The folder it is in (`VcsVirtualFolder`), which has nothing else in it and is in no other.
    RevisionFolder(Rc<RevisionItem>),
    /// A file or folder of a commit in the Repositories tool window (`VcsVirtualFile`, `GitDirectoryVirtualFile`).
    Browsed(BrowsedItem),
    /// A tab of the log in the editor (`DefaultVcsLogFile`), which is in no folder.
    Log(Rc<LogItem>),
}

pub(crate) struct LogItem {
    /// Its tab's path.
    pub path: MachinePathBuf,
    pub name: SharedString,
    pub icon: &'static str,
}

#[derive(Clone)]
pub(crate) struct BrowsedItem {
    pub commit: Arc<BrowsedCommit>,
    pub entry: FolderEntry,
    /// Where nothing is on the disk, so that nothing takes it for a file there.
    path: MachinePathBuf,
}

impl BrowsedItem {
    pub fn new(commit: Arc<BrowsedCommit>, entry: FolderEntry) -> Self {
        let place = MachinePath::new(std::path::MAIN_SEPARATOR_STR).join(format!("browsed:{}", commit.hash()));
        Self { path: place.join(&entry.path), commit, entry }
    }

    pub fn is_folder(&self) -> bool {
        self.entry.kind == FolderEntryKind::Folder
    }

    /// The folders it is in from the repository's root down, and itself.
    fn trail(self) -> Vec<Item> {
        let folder = |path: &MachinePath| {
            Self::new(self.commit.clone(), FolderEntry { path: crate::git::plain(path), kind: FolderEntryKind::Folder })
        };
        let mut trail: Vec<_> = MachinePath::new(&self.entry.path).ancestors().skip(1).map(folder).map(Item::Browsed).collect();
        trail.reverse();
        trail.push(Item::Browsed(self));
        trail
    }

    async fn children(&self) -> Vec<Item> {
        let entries = if self.is_folder() { self.commit.folder(MachinePath::new(&self.entry.path)).await } else { return Vec::new() };
        let entries = entries.inspect_err(|error| log::error!("cannot list {}: {error}", self.entry.path.display()));
        let item = |entry: &FolderEntry| Item::Browsed(Self::new(self.commit.clone(), entry.clone()));
        entries.iter().flat_map(|entries| entries.iter()).map(item).collect()
    }

    fn text(&self) -> String {
        let name = |path: &MachinePath| path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        match self.entry.path.as_os_str().is_empty() {
            true => name(self.commit.root()),
            false if self.is_folder() => name(MachinePath::new(&self.entry.path)),
            false => format!("{} ({})", name(MachinePath::new(&self.entry.path)), crate::change_diff::short_hash(self.commit.hash())),
        }
    }
}

pub(crate) struct RevisionItem {
    /// Its tab's path.
    pub path: MachinePathBuf,
    pub name: SharedString,
    pub folder: SharedString,
    pub icon: &'static str,
}

/// The same thing, whatever has changed about it since.
impl PartialEq for Item {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Folder(a), Self::Folder(b)) => a == b,
            (Self::File { path: a, .. }, Self::File { path: b, .. }) => a == b,
            (Self::Symbol { path: a, members: in_a, id: at_a }, Self::Symbol { path: b, members: in_b, id: at_b }) => {
                a == b && in_a.keys[*at_a] == in_b.keys[*at_b]
            }
            (Self::Revision(a), Self::Revision(b)) | (Self::RevisionFolder(a), Self::RevisionFolder(b)) => a.path == b.path,
            (Self::Log(a), Self::Log(b)) => a.path == b.path,
            (Self::Browsed(a), Self::Browsed(b)) => Arc::ptr_eq(&a.commit, &b.commit) && a.entry == b.entry,
            _ => false,
        }
    }
}

impl Item {
    pub fn path(&self) -> &MachinePath {
        match self {
            Self::Folder(path) | Self::File { path, .. } | Self::Symbol { path, .. } => path,
            Self::Revision(revision) => &revision.path,
            Self::RevisionFolder(revision) => revision.path.parent().unwrap_or(&revision.path),
            Self::Browsed(browsed) => &browsed.path,
            Self::Log(log) => &log.path,
        }
    }

    pub fn symbol(&self) -> Option<&FileSymbol> {
        match self {
            Self::Symbol { members, id, .. } => Some(&members.nodes.all[*id].symbol),
            _ => None,
        }
    }

    pub fn text(&self) -> SharedString {
        match self {
            Self::Revision(revision) => return revision.name.clone(),
            Self::RevisionFolder(revision) => return revision.folder.clone(),
            Self::Browsed(browsed) => return browsed.text().into(),
            Self::Log(log) => return log.name.clone(),
            _ => {}
        }
        match self.symbol() {
            Some(symbol) => symbol.name.clone().into(),
            // `ScratchRootType`'s display name.
            None if matches!(self, Self::Folder(path) if is_scratch_root(path)) => "Scratches".into(),
            // The root of the file system has no name.
            None => {
                let path = self.path();
                path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned()).into()
            }
        }
    }

    pub fn icon(&self) -> &'static str {
        match self {
            Self::Folder(_) | Self::RevisionFolder(_) => jolt_ui::icons::nodes::FOLDER,
            Self::File { icon, .. } => icon,
            Self::Revision(revision) => revision.icon,
            Self::Log(log) => log.icon,
            Self::Browsed(browsed) if browsed.is_folder() => jolt_ui::icons::nodes::FOLDER,
            Self::Browsed(browsed) => crate::file_type::file_icon_for(MachinePath::new(&browsed.entry.path)),
            Self::Symbol { members, id, .. } => crate::search_everywhere::symbol_icon(members.nodes.all[*id].symbol.kind),
        }
    }

    /// `PsiDirectory.isModuleContentRoot`: the project's folder, or one that is in no other.
    pub fn is_content_root(&self, root: &MachinePath) -> bool {
        match self {
            Self::RevisionFolder(_) => true,
            Self::Folder(path) => path == root || path.parent().is_none(),
            Self::Browsed(browsed) => browsed.entry.path.as_os_str().is_empty(),
            _ => false,
        }
    }

    pub fn is_folder(&self) -> bool {
        matches!(self, Self::Folder(_) | Self::RevisionFolder(_)) || matches!(self, Self::Browsed(browsed) if browsed.is_folder())
    }

    /// `NavBarItem.navigateOnClick`: choosing it goes to it rather than on to what is in it.
    fn navigates_on_click(&self) -> bool {
        !self.is_folder()
    }

    /// `NavBarItem.weight`, for the order of the items: folders, what files declare, then files.
    fn weight(&self) -> u32 {
        match self {
            _ if self.is_folder() => 4,
            Self::Symbol { .. } => 3,
            _ => 2,
        }
    }
}

/// `ScratchFileServiceImpl.NavBarExtension.additionalRoots`: the folder that scratch files are in.
fn is_scratch_root(folder: &MachinePath) -> bool {
    crate::project_view::scratch_dir().is_some_and(|scratches| folder == scratches)
}

/// The bar's items for a file or folder and the symbols of it around `caret`, up from the project's folder or the scratch
/// files' one, or from the root of the file system for one in neither.
pub(crate) fn trail(target: Item, root: &MachinePath, members: Option<(&Rc<Members>, usize)>) -> Vec<Item> {
    let path = target.path().to_owned();
    if matches!(target, Item::File { local: false, .. }) {
        return vec![target];
    }
    match target {
        Item::Revision(ref revision) => return vec![Item::RevisionFolder(revision.clone()), target],
        Item::Browsed(browsed) => return browsed.trail(),
        Item::Log(_) => return vec![target],
        _ => {}
    }
    let scratches = crate::project_view::scratch_dir();
    let root = [Some(root), scratches.as_deref()].into_iter().flatten().find(|root| path.starts_with(root));
    let mut folders: Vec<Item> = path
        .ancestors()
        .skip(1)
        .take_while(|folder| root.is_none_or(|root| folder.starts_with(root)))
        .filter(|folder| !folder.as_os_str().is_empty())
        .map(|folder| Item::Folder(folder.to_owned()))
        .collect();
    folders.reverse();
    folders.push(target);
    folders.extend(members.into_iter().flat_map(|(members, caret)| members.around(&path, caret)));
    folders
}

/// What is in an item, in the order of its popup (`children`, `NavBarItem.compareTo`): a folder's files and folders but those
/// excluded or ignored, or what a file or a symbol declares.
pub(crate) async fn children(item: &Item, reader: &Reader, members: Option<&Rc<Members>>) -> Vec<Item> {
    let mut children = match item {
        Item::Folder(folder) => {
            let entries = reader.read(folder).await.into_iter().filter(|entry| !entry.is_excluded);
            entries.map(|entry| if entry.is_folder { Item::Folder(entry.path) } else { file(entry.path) }).collect()
        }
        Item::File { path, .. } => members.map(|members| members.items(path, &members.nodes.top)).unwrap_or_default(),
        Item::Symbol { path, members, id } => members.items(path, &members.nodes.all[*id].children),
        Item::Revision(_) | Item::Log(_) => Vec::new(),
        Item::RevisionFolder(revision) => vec![Item::Revision(revision.clone())],
        Item::Browsed(browsed) => browsed.children().await,
    };
    children.sort_by(|a, b| b.weight().cmp(&a.weight()).then_with(|| jolt_ui::strings::natural_compare(&a.text(), &b.text())));
    children
}

pub(crate) fn file(path: MachinePathBuf) -> Item {
    let icon = crate::file_type::file_icon_for(&path);
    Item::File { path, icon, local: true }
}

/// What choosing an item in a popup leads to (`ExpandResult`).
pub(crate) enum Expanded {
    Navigate(Item),
    /// The bar goes on with these items, the popup with those.
    Next {
        trail: Vec<Item>,
        children: Vec<Item>,
    },
}

/// `autoExpand`: goes on through folders with a single folder in them. Only a chosen item is gone to, not one found so.
pub(crate) async fn auto_expand(chosen: Item, children: impl AsyncFn(&Item) -> Vec<Item>) -> Expanded {
    let mut inside = children(&chosen).await;
    if inside.is_empty() || chosen.navigates_on_click() {
        return Expanded::Navigate(chosen);
    }
    let (mut trail, mut current) = (Vec::new(), chosen);
    loop {
        match inside.len() {
            0 => return Expanded::Next { trail, children: vec![current] },
            1 if current.navigates_on_click() => return Expanded::Next { trail, children: vec![current] },
            1 => {
                trail.push(current);
                current = inside.remove(0);
                inside = children(&current).await;
            }
            _ => {
                trail.push(current);
                return Expanded::Next { trail, children: inside };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::executor::block_on;
    use jolt_lsp::types::SymbolKind;

    fn symbol(name: &str, range: std::ops::Range<usize>, children: Vec<FileSymbol>) -> FileSymbol {
        FileSymbol { name: name.into(), detail: None, kind: SymbolKind::CLASS, deprecated: false, start: range.start, range, children }
    }

    fn texts(items: &[Item]) -> Vec<String> {
        items.iter().map(|item| item.text().to_string()).collect()
    }

    #[test]
    fn trail_goes_from_the_project_to_the_caret() {
        let root = MachinePath::new("/work/demo");
        let members = Members::new(vec![symbol("a", 0..10, vec![]), symbol("b", 12..40, vec![symbol("c", 20..30, vec![])])]);
        let at = |path: &str, caret| texts(&trail(file(path.into()), root, Some((&members, caret))));
        assert_eq!(at("/work/demo/src/main.rs", 25), ["demo", "src", "main.rs", "b", "c"]);
        assert_eq!(at("/work/demo/src/main.rs", 11), ["demo", "src", "main.rs"]);
        // A file outside the project is found from the root of the file system.
        assert_eq!(texts(&trail(file("/etc/hosts".into()), root, None)), ["/", "etc", "hosts"]);
        assert_eq!(texts(&trail(Item::Folder(root.into()), root, None)), ["demo"]);
        let revision = Item::File { path: "/work/demo/a.rs".into(), icon: "", local: false };
        assert_eq!(texts(&trail(revision, root, None)), ["a.rs"]);
    }

    #[test]
    fn items_stay_the_same_after_an_edit() {
        let before = Members::new(vec![symbol("a", 0..10, vec![]), symbol("a", 12..20, vec![])]);
        let after = Members::new(vec![symbol("a", 0..11, vec![]), symbol("a", 13..21, vec![])]);
        let path = MachinePath::new("a.rs");
        assert!(before.around(path, 15) == after.around(path, 15));
        assert!(before.around(path, 15) != after.around(path, 5));
    }

    #[test]
    fn choosing_goes_through_single_folders() {
        // a/b/c holds two files, d/e/f one file, g nothing.
        let inside = async |item: &Item| -> Vec<Item> {
            let folder = |path: &str| Item::Folder(path.into());
            match item.path().to_str().unwrap() {
                "a" => vec![folder("a/b")],
                "a/b" => vec![folder("a/b/c")],
                "a/b/c" => vec![file("a/b/c/1.rs".into()), file("a/b/c/2.rs".into())],
                "d" => vec![folder("d/e")],
                "d/e" => vec![file("d/e/f.rs".into())],
                _ => Vec::new(),
            }
        };
        let next = |path: &str| match block_on(auto_expand(Item::Folder(path.into()), inside)) {
            Expanded::Next { trail, children } => (texts(&trail), texts(&children)),
            Expanded::Navigate(item) => (vec![], vec![format!("to {}", item.text())]),
        };
        let owned = |items: &[&str]| items.iter().map(|item| item.to_string()).collect::<Vec<_>>();
        assert_eq!(next("a"), (owned(&["a", "b", "c"]), owned(&["1.rs", "2.rs"])));
        // A single file isn't gone to by itself.
        assert_eq!(next("d"), (owned(&["d", "e"]), owned(&["f.rs"])));
        assert_eq!(next("g"), (vec![], owned(&["to g"])));
        assert!(matches!(block_on(auto_expand(file("a/b/c/1.rs".into()), inside)), Expanded::Navigate(_)));
    }

    #[gpui::test]
    fn popups_list_folders_first(cx: &mut gpui::TestAppContext) {
        let root = std::env::temp_dir().join(format!("jolt-nav-bar-{}", std::process::id()));
        std::fs::create_dir_all(root.join("zeta")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        for name in ["b10.rs", "b9.rs", "A.txt"] {
            std::fs::write(root.join(name), "").unwrap();
        }
        let reader = cx.update(|cx| Reader::new(MachinePath::new(&root), cx));
        let folder = Item::Folder(root.clone().into());
        let items = crate::test_support::wait(async move { children(&folder, &reader, None).await }, cx);
        assert_eq!(texts(&items), ["zeta", "A.txt", "b9.rs", "b10.rs"]);
        std::fs::remove_dir_all(root).unwrap();
    }
}
