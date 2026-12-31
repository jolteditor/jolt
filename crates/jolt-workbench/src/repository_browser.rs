// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/impl/RepositoryBrowser.kt
// - plugins/git4idea/backend/src/log/GitBrowseRepoAtRevisionAction.kt
// - plugins/git4idea/backend/src/log/GitDirectoryVirtualFile.kt
// - platform/platform-impl/src/com/intellij/openapi/fileChooser/ex/FileSystemTreeImpl.java
// - platform/platform-impl/src/com/intellij/openapi/fileChooser/tree/FileTreeModel.java
// - platform/platform-impl/src/com/intellij/openapi/fileChooser/tree/FileRenderer.java

//! The Repositories tool window: a repository's files as a commit has them. A folder is read when it expands.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Pixels, Point, Render, SharedString, Task,
    Window, div, prelude::*,
};
use jolt_git::{FolderEntry, FolderEntryKind};
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::popup_menu::{ActionShortcuts, ActionTexts, MenuEntry, MenuItem};
use jolt_ui::tree::{CellState, Tree, TreeEvent, TreeLayout, TreeNode, TreeRow};
use jolt_ui::{ActiveTheme as _, PerformAction, current_theme};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::change_diff::{ChangeRequest, short_hash};
use crate::contents::{Content, ContentManager, Contents};
use crate::context_menus::action_icon;
use crate::git::Repository;
use crate::main_menu::message;

pub(crate) const BROWSE_REPOSITORY: &str = "Git.BrowseRepoAtRevision";
const EDIT_SOURCE: &str = "EditSource";
/// `VcsActions.DIFF_AFTER_WITH_LOCAL`.
const COMPARE_WITH_LOCAL: &str = "Vcs.ShowDiffWithLocal";

/// A commit's files and folders, each folder read once (`GitDirectoryVirtualFile`).
pub(crate) struct BrowsedCommit {
    repository: Repository,
    hash: String,
    /// What the folders read so far hold, by their paths from the repository's root.
    folders: Mutex<HashMap<MachinePathBuf, Arc<[FolderEntry]>>>,
}

impl BrowsedCommit {
    fn new(repository: Repository, hash: String) -> Arc<Self> {
        Arc::new(Self { repository, hash, folders: Mutex::default() })
    }

    pub fn root(&self) -> &MachinePath {
        self.repository.root()
    }

    pub fn repository(&self) -> &Repository {
        &self.repository
    }

    pub fn hash(&self) -> &str {
        &self.hash
    }

    fn known(&self, folder: &MachinePath) -> Option<Arc<[FolderEntry]>> {
        self.folders.lock().unwrap().get(folder).cloned()
    }

    /// What a folder holds, in the tree's order (`cachedChildren`).
    pub async fn folder(&self, folder: &MachinePath) -> jolt_git::Result<Arc<[FolderEntry]>> {
        if let Some(known) = self.known(folder) {
            return Ok(known);
        }
        let mut entries = self.repository.list_folder(&self.hash, folder).await?;
        sort(&mut entries);
        Ok(self.folders.lock().unwrap().entry(folder.to_owned()).or_insert(entries.into()).clone())
    }
}

/// `FileTreeModel.State.compare`: folders first, then by name.
fn sort(entries: &mut [FolderEntry]) {
    let name = |entry: &FolderEntry| entry.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    entries.sort_by(|a, b| {
        let is_file = |entry: &FolderEntry| entry.kind != FolderEntryKind::Folder;
        is_file(a).cmp(&is_file(b)).then_with(|| jolt_ui::strings::natural_compare(&name(a), &name(b)))
    });
}

fn nodes(commit: &BrowsedCommit, folder: &MachinePath) -> Vec<TreeNode<MachinePathBuf>> {
    let node = |entry: &FolderEntry| match entry.kind {
        FolderEntryKind::Folder => TreeNode::branch(entry.path.clone().into(), nodes(commit, MachinePath::new(&entry.path))),
        FolderEntryKind::File | FolderEntryKind::Submodule => TreeNode::leaf(entry.path.clone().into()),
    };
    commit.known(folder).iter().flat_map(|entries| entries.iter()).map(node).collect()
}

fn name(path: &MachinePath) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// `FileRenderer.customize`.
fn cell(row: &TreeRow<MachinePathBuf>, row_height: f32, cx: &App) -> ColoredCell {
    let name = name(&row.id);
    let icon = if row.leaf { crate::project_view::file_icon(&name) } else { jolt_ui::icons::nodes::FOLDER };
    ColoredCell::new(row_height).icon(icon).append(Fragment::new(name, current_theme::tree::foreground(cx.theme())))
}

pub(crate) enum RepositoryBrowserEvent {
    /// Open files, by their paths from the repository's root.
    Open(Vec<MachinePathBuf>),
    CompareWithLocal(Vec<ChangeRequest>),
    ContextMenu(Point<Pixels>),
}

pub(crate) struct RepositoryBrowser {
    commit: Arc<BrowsedCommit>,
    tree: Entity<Tree<MachinePathBuf>>,
    reading: HashMap<MachinePathBuf, Task<()>>,
}

impl EventEmitter<RepositoryBrowserEvent> for RepositoryBrowser {}

impl RepositoryBrowser {
    fn new(commit: Arc<BrowsedCommit>, cx: &mut Context<Self>) -> Self {
        let tree = cx.new(|cx| {
            let renderer = |row: &TreeRow<MachinePathBuf>, state: CellState, _: &mut Window, cx: &mut App| {
                let cell = cell(row, state.row_height, cx);
                jolt_ui::tree::paint_element(jolt_ui::speed_search::highlight(cell, 1, state.speed_search.as_deref()))
            };
            let mut tree = Tree::new(TreeLayout::from_theme(cx), renderer, cx);
            tree.set_multiple_selection(true);
            tree.set_cell_width(|row, window, cx| cell(row, 0., cx).preferred_width(window, cx));
            tree.set_search_text(|path: &MachinePathBuf| name(path));
            tree.set_empty_text(ActionTexts::message("messages.UIBundle", "message.nothingToShow", &[], cx), cx);
            tree
        });
        cx.subscribe(&tree, |this, _, event: &TreeEvent<MachinePathBuf>, cx| match event {
            // `performEnterAction`: a leaf selected last opens all that are selected.
            TreeEvent::Activated(_) => this.open(cx),
            TreeEvent::ExpansionChanged(folder) => this.read(folder.clone(), cx),
            TreeEvent::ContextMenu { position, .. } => cx.emit(RepositoryBrowserEvent::ContextMenu(*position)),
            TreeEvent::SelectionChanged(_) => cx.notify(),
            _ => {}
        })
        .detach();
        let mut this = Self { commit, tree, reading: HashMap::new() };
        this.read(MachinePathBuf::new(), cx);
        this
    }

    fn title(&self, cx: &App) -> SharedString {
        let root = name(self.commit.root());
        message("messages.GitBundle", "tab.title.repo.root.name.at.revision", &[&root, short_hash(&self.commit.hash)], cx).into()
    }

    pub fn tree(&self) -> &Entity<Tree<MachinePathBuf>> {
        &self.tree
    }

    pub fn commit(&self) -> &Arc<BrowsedCommit> {
        &self.commit
    }

    /// Reads what a folder holds the first time that it is expanded.
    fn read(&mut self, folder: MachinePathBuf, cx: &mut Context<Self>) {
        let is_root = folder.as_os_str().is_empty();
        if self.reading.contains_key(&folder) || !(is_root || self.tree.read(cx).is_expanded(&folder)) {
            return;
        }
        let entries = cx.background_spawn({
            let (commit, folder) = (self.commit.clone(), folder.clone());
            async move { commit.folder(&folder).await }
        });
        let read = cx.spawn({
            let folder = folder.clone();
            async move |this, cx| {
                let entries = entries.await;
                this.update(cx, |this, cx| {
                    match entries {
                        Ok(entries) => this.show(&entries, cx),
                        Err(error) => {
                            log::error!("cannot list {}: {error}", folder.display());
                            // Expanding it again asks again.
                            this.reading.remove(&folder);
                            this.tree.update(cx, |tree, cx| tree.set_expanded(folder, false, cx));
                        }
                    }
                })
                .ok();
            }
        });
        self.reading.insert(folder, read);
    }

    /// Shows what has been read, the last of it being `entries`.
    fn show(&mut self, entries: &[FolderEntry], cx: &mut Context<Self>) {
        let roots = nodes(&self.commit, MachinePath::new(""));
        self.tree.update(cx, |tree, cx| {
            tree.set_roots(roots, cx);
            // `DefaultTreeUI.handleAutoExpand`: an only child expands as well.
            if let [only] = entries
                && only.kind == FolderEntryKind::Folder
            {
                tree.set_expanded(only.path.clone().into(), true, cx);
            }
        });
        cx.notify();
    }

    fn entry(&self, path: &MachinePath) -> Option<FolderEntry> {
        self.commit.known(path.parent()?)?.iter().find(|entry| entry.path == path).cloned()
    }

    /// The selected files, from the repository's root, in the order they were selected.
    fn files(&self, cx: &App) -> Vec<MachinePathBuf> {
        let selected = self.tree.read(cx).selection_order().into_iter();
        selected.filter(|path| self.entry(path).is_some_and(|entry| entry.kind != FolderEntryKind::Folder)).collect()
    }

    /// The first of the selected files and folders.
    pub fn selected(&self, cx: &App) -> Option<FolderEntry> {
        self.entry(self.tree.read(cx).selection_order().first()?)
    }

    pub fn is_scrolled(&self, cx: &App) -> bool {
        self.tree.read(cx).is_scrolled()
    }

    fn open(&self, cx: &mut Context<Self>) {
        let files = self.files(cx);
        if !files.is_empty() {
            cx.emit(RepositoryBrowserEvent::Open(files));
        }
    }

    /// `createChangeVsLocal`.
    fn against_local(&self, file: &MachinePath, cx: &App) -> ChangeRequest {
        ChangeRequest::file_with_local(self.commit.root(), &self.commit.hash, &self.commit.root().join(file), cx)
    }

    /// Edit Source and Compare with Local.
    pub fn menu(&self, cx: &App) -> Vec<MenuEntry> {
        let has_files = !self.files(cx).is_empty();
        // `BaseNavigateToSourceAction.update` hides Edit Source in a menu where it can't be done.
        let shown = [(EDIT_SOURCE, "AllIcons.Actions.EditSource"), (COMPARE_WITH_LOCAL, "")].into_iter().skip(!has_files as usize);
        let entry = |(id, icon): (&'static str, &str)| {
            let mut item = MenuItem::new(id, ActionTexts::text(id, None, cx).unwrap_or_default());
            item.shortcut = ActionShortcuts::text(id, cx);
            item.icon = action_icon(icon);
            item.set_enabled(has_files);
            MenuEntry::Item(item)
        };
        shown.map(entry).collect()
    }

    /// Performs an action of the menu or the keymap; false for another's.
    pub fn perform(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let files = self.files(cx);
        if files.is_empty() {
            return false;
        }
        match id {
            EDIT_SOURCE => self.open(cx),
            COMPARE_WITH_LOCAL => {
                let chain = files.iter().map(|file| self.against_local(file, cx)).collect();
                cx.emit(RepositoryBrowserEvent::CompareWithLocal(chain));
            }
            _ => return false,
        }
        true
    }
}

impl Focusable for RepositoryBrowser {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.tree.focus_handle(cx)
    }
}

impl Render for RepositoryBrowser {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .on_action(cx.listener(|this, action: &PerformAction, _, cx| {
                if !this.perform(&action.id, cx) {
                    cx.propagate();
                }
            }))
            .child(self.tree.clone())
    }
}

pub(crate) enum RepositoryBrowsersEvent {
    Show,
    /// The last tab closed: the tool window goes.
    Hide,
    View(Entity<RepositoryBrowser>, RepositoryBrowserEvent),
}

/// The tool window's tabs, one for each commit.
pub(crate) struct RepositoryBrowsers {
    contents: Contents<RepositoryBrowser>,
}

impl EventEmitter<RepositoryBrowsersEvent> for RepositoryBrowsers {}

impl RepositoryBrowsers {
    pub fn new(cx: &mut App) -> Self {
        Self { contents: Contents::new(cx) }
    }

    /// `showRepositoryBrowser`.
    pub fn browse(&mut self, repository: Repository, hash: String, cx: &mut Context<Self>) {
        let is_it = |view: &RepositoryBrowser| view.commit.hash == hash && view.commit.repository == repository;
        if let Some(index) = self.contents.tabs.iter().position(|tab| is_it(tab.view.read(cx))) {
            self.select(index, cx);
        } else {
            let view = cx.new(|cx| RepositoryBrowser::new(BrowsedCommit::new(repository, hash), cx));
            let title = view.read(cx).title(cx);
            cx.observe(&view, |_, _, cx| cx.notify()).detach();
            let events = cx.subscribe(&view, |_, view, event: &RepositoryBrowserEvent, cx| {
                let event = match event {
                    RepositoryBrowserEvent::Open(files) => RepositoryBrowserEvent::Open(files.clone()),
                    RepositoryBrowserEvent::CompareWithLocal(chain) => RepositoryBrowserEvent::CompareWithLocal(chain.clone()),
                    RepositoryBrowserEvent::ContextMenu(position) => RepositoryBrowserEvent::ContextMenu(*position),
                };
                cx.emit(RepositoryBrowsersEvent::View(view, event));
            });
            self.contents.push(Content { view, title, pinned: false, _events: events });
        }
        cx.emit(RepositoryBrowsersEvent::Show);
        cx.notify();
    }

    /// `ToolWindowHeader.paintComponent`: several tabs, or scrolled away from the top.
    pub fn has_header_line(&self, cx: &App) -> bool {
        self.contents.tabs.len() > 1 || self.contents.selected().is_some_and(|tab| tab.view.read(cx).is_scrolled(cx))
    }
}

impl ContentManager for RepositoryBrowsers {
    type View = RepositoryBrowser;

    fn contents(&self) -> &Contents<RepositoryBrowser> {
        &self.contents
    }

    fn contents_mut(&mut self) -> &mut Contents<RepositoryBrowser> {
        &mut self.contents
    }

    fn emptied(&mut self, cx: &mut Context<Self>) {
        cx.emit(RepositoryBrowsersEvent::Hide);
    }
}

impl Render for RepositoryBrowsers {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().children(self.contents.selected().map(|tab| tab.view.clone()))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::TestAppContext;

    use super::*;
    use crate::nav_bar::{BrowsedItem, Item};
    use crate::test_support::{commit, load_texts, repository};

    const FILES: [(&str, &str); 5] = [("b10.txt", "1"), ("b9.txt", "1"), (".hidden", "1"), ("src/in/deep/x.rs", "1"), ("Zoo/y", "1")];

    /// The rows by their names, a folder's with a slash, each under its folder.
    fn rows(view: &Entity<RepositoryBrowser>, cx: &TestAppContext) -> Vec<String> {
        let row =
            |row: &TreeRow<MachinePathBuf>| format!("{}{}{}", " ".repeat(row.depth - 1), name(&row.id), if row.leaf { "" } else { "/" });
        cx.read(|cx| view.read(cx).tree.read(cx).rows().iter().map(row).collect())
    }

    fn select(view: &Entity<RepositoryBrowser>, paths: &[&str], cx: &mut TestAppContext) {
        let tree = cx.read(|cx| view.read(cx).tree.clone());
        tree.update(cx, |tree, cx| tree.select_many(paths.iter().map(MachinePathBuf::from).collect(), cx));
    }

    #[gpui::test]
    fn shows_the_files_of_a_commit(cx: &mut TestAppContext) {
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            load_texts(cx);
        });
        let (folder, repository) = repository(&FILES);
        let first = repository.head().unwrap();
        std::fs::remove_file(folder.path().join("b9.txt")).unwrap();
        commit(MachinePath::new(folder.path()), &[("b10.txt", "2")], "second");
        let _files = crate::test_support::know(MachinePath::new(repository.root()), &[""], cx);
        let browsers = cx.new(|cx| RepositoryBrowsers::new(cx));
        let events: Rc<RefCell<Vec<String>>> = Rc::default();
        cx.update(|cx| {
            let events = events.clone();
            cx.subscribe(&browsers, move |_, event: &RepositoryBrowsersEvent, _| {
                let names = |files: &[MachinePathBuf]| files.iter().map(|file| name(file)).collect::<Vec<_>>().join(" ");
                events.borrow_mut().push(match event {
                    RepositoryBrowsersEvent::Show => "show".to_owned(),
                    RepositoryBrowsersEvent::Hide => "hide".to_owned(),
                    RepositoryBrowsersEvent::View(_, RepositoryBrowserEvent::Open(files)) => format!("open {}", names(files)),
                    RepositoryBrowsersEvent::View(_, RepositoryBrowserEvent::CompareWithLocal(chain)) => {
                        let sides = |change: &ChangeRequest| [&change.before, &change.after].map(|side| side.is_some());
                        format!("compare {:?}", chain.iter().map(sides).collect::<Vec<_>>())
                    }
                    RepositoryBrowsersEvent::View(_, RepositoryBrowserEvent::ContextMenu(_)) => "menu".to_owned(),
                });
            })
            .detach();
        });
        let at = crate::test_support::on_worker(&repository, cx);
        let browse = |hash: &str, cx: &mut TestAppContext| {
            browsers.update(cx, |browsers, cx| browsers.browse(at.clone(), hash.to_owned(), cx));
            cx.run_until_parked();
            cx.read(|cx| browsers.read(cx).contents().selected().unwrap().view.clone())
        };
        let view = browse(&first, cx);
        // Folders come first, and numbers count.
        assert_eq!(rows(&view, cx), ["src/", "Zoo/", ".hidden", "b9.txt", "b10.txt"]);
        let title = cx.read(|cx| view.read(cx).title(cx));
        assert_eq!(title, format!("{} at {}", name(MachinePath::new(repository.root())), short_hash(&first)));

        // A folder's only folder opens with it.
        let tree = cx.read(|cx| view.read(cx).tree.clone());
        tree.update(cx, |tree, cx| tree.set_expanded("src".into(), true, cx));
        cx.run_until_parked();
        assert_eq!(rows(&view, cx)[..4], ["src/", " in/", "  deep/", "   x.rs"]);

        // Only files open and compare; one that is gone from the disk has no other side.
        let menu = |cx: &TestAppContext| {
            let entry = |entry: &MenuEntry| matches!(entry, MenuEntry::Item(item) if item.enabled);
            cx.read(|cx| view.read(cx).menu(cx).iter().map(entry).collect::<Vec<_>>())
        };
        let perform = |id: &str, cx: &mut TestAppContext| view.update(cx, |view, cx| view.perform(id, cx));
        select(&view, &["src"], cx);
        assert_eq!((menu(cx), perform(EDIT_SOURCE, cx)), (vec![false], false));
        select(&view, &["src", "b9.txt", "b10.txt"], cx);
        assert_eq!(menu(cx), [true, true]);
        events.take();
        assert!(perform(EDIT_SOURCE, cx) && perform(COMPARE_WITH_LOCAL, cx) && !perform("Refresh", cx));
        assert_eq!(events.take(), ["open b9.txt b10.txt", "compare [[true, false], [true, true]]"]);

        // The same commit is shown once.
        let head = repository.head().unwrap();
        let second = browse(&head, cx);
        assert_eq!(rows(&second, cx), ["src/", "Zoo/", ".hidden", "b10.txt"]);
        assert!(browse(&first, cx) == view && cx.read(|cx| browsers.read(cx).contents().tabs.len()) == 2);
        events.take();
        browsers.update(cx, |browsers, cx| browsers.close(0, cx));
        browsers.update(cx, |browsers, cx| browsers.close(0, cx));
        assert_eq!(events.take(), ["hide"]);
    }

    #[gpui::test]
    fn the_navigation_bar_goes_through_its_folders(cx: &mut gpui::TestAppContext) {
        let (_folder, repository) = repository(&FILES);
        let hash = repository.head().unwrap();
        let commit = BrowsedCommit::new(crate::test_support::on_worker(&repository, cx), hash.clone());
        let entry = FolderEntry { path: "src/in/deep/x.rs".into(), kind: FolderEntryKind::File };
        let item = Item::Browsed(BrowsedItem::new(commit.clone(), entry));
        let texts = |items: &[Item]| items.iter().map(|item| item.text().to_string()).collect::<Vec<_>>();
        let trail = crate::nav_bar::trail(item.clone(), commit.root(), None);
        let file = format!("x.rs ({})", short_hash(&hash));
        assert_eq!(texts(&trail), [name(commit.root()).as_str(), "src", "in", "deep", file.as_str()]);
        assert!(trail[4] == item && trail[0].is_content_root(MachinePath::new("/elsewhere")) && !item.path().as_local().unwrap().exists());
        let inside = |item: &Item| {
            let (item, reader) = (item.clone(), cx.update(|cx| crate::project_files::Reader::new(commit.root(), cx)));
            crate::test_support::wait(async move { crate::nav_bar::children(&item, &reader, None).await }, cx)
        };
        assert_eq!(texts(&inside(&trail[3])), [file.as_str()]);
        assert!(inside(&item).is_empty() && inside(&trail[0]).len() == 5);
    }
}
