//! The worktrees in the list, below the repository's own folder. They are read without git: the projects may be closed, or not trusted.

use std::collections::{BTreeSet, HashMap};
use std::time::SystemTime;

use gpui::{Context, Pixels, Point, SharedString, Window};
use jolt_protocol::GitWorktreeOf;
use jolt_protocol::ReadGitRepositories;
use jolt_settings::AppProperties;
use jolt_ui::popup_menu::{ContextMenu, MenuEntry, MenuItem};
use jolt_ui::tree::TreeNode;
use jolt_util::machine_path::{Machine, MachinePath, MachinePathBuf};

use super::ProjectSidebar;
use super::listing::{Item, Row, name_of};
use crate::OpenProjects;
use crate::{context_menus, projects_window, workers, worktree_operations};

/// How many worktrees show below a project, the open ones first and then those that were used last.
const SHOWN: usize = 3;
/// The projects whose worktrees show.
const EXPANDED: &str = "projects.expanded";

/// What there is to know of a project's repository.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Repository {
    pub branch: Option<SharedString>,
    pub has_commits: bool,
    /// The folder with what the worktrees share, by which they are trusted.
    pub shared: MachinePathBuf,
    /// Those beside its own folder, the one used last first.
    pub worktrees: Vec<Worktree>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Worktree {
    pub root: MachinePathBuf,
    /// What its line says: its branch, or what was committed last if that has a generated name.
    pub name: SharedString,
    pub branch: Option<SharedString>,
    pub used: Option<SystemTime>,
}

impl Repository {
    /// The one that was read for the project in `folder`, if that is its top folder. The worktrees of another are listed with that.
    fn of(folder: &MachinePath, read: jolt_protocol::GitRepository) -> Option<Self> {
        let machine = folder.machine();
        if machine.path(&read.root) != folder {
            return None;
        }
        Some(Self {
            branch: read.branch.map(Into::into),
            has_commits: read.has_commits,
            shared: machine.path(&read.shared),
            worktrees: if read.is_worktree { Vec::new() } else { Worktree::beside(&machine, read.worktrees) },
        })
    }
}

impl Worktree {
    /// Those beside the repository's own folder, the one used last first.
    fn beside(machine: &Machine, all: Vec<jolt_protocol::GitWorktree>) -> Vec<Self> {
        let linked = all.into_iter().filter(|worktree| !worktree.is_main && worktree.is_there);
        let mut linked: Vec<_> = linked.filter_map(|worktree| Self::of(machine, worktree)).collect();
        linked.sort_by(|a, b| b.used.cmp(&a.used));
        linked
    }

    fn of(machine: &Machine, read: jolt_protocol::GitWorktree) -> Option<Self> {
        let root = machine.path(&read.folder);
        let head = read.branch.clone().unwrap_or_else(|| name_of(&root).to_string());
        let name = if is_generated(&head) { read.message.unwrap_or(head) } else { head };
        Some(Self { root: root, name: name.into(), branch: read.branch.map(Into::into), used: read.last_used })
    }
}

/// A folder of a repository, for the menu of branches.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Folder {
    pub root: MachinePathBuf,
    /// As in the list; the repository's own has its branch.
    pub name: SharedString,
    pub is_main: bool,
}

/// The folders of the repository, its own first and then the one used last first; none when it has no other.
pub(crate) fn folders(machine: &Machine, repository: jolt_protocol::GitRepository) -> Vec<Folder> {
    let main = repository.worktrees.iter().find(|worktree| worktree.is_main).cloned();
    let linked = Worktree::beside(machine, repository.worktrees);
    if linked.is_empty() {
        return Vec::new();
    }
    let main = main.and_then(|main| {
        let root = machine.path(&main.folder);
        Some(Folder { name: main.branch.map_or_else(|| name_of(&root), SharedString::from), root: root, is_main: true })
    });
    main.into_iter().chain(linked.into_iter().map(|worktree| Folder { root: worktree.root, name: worktree.name, is_main: false })).collect()
}

/// Whether a program made up the name, which says nothing then: it ends with some hexadecimal digits, as in `agent-a074cbb1`.
fn is_generated(name: &str) -> bool {
    let end = name.rsplit(['-', '_', '/']).next().unwrap_or_default();
    let has = |is: fn(&u8) -> bool| end.as_bytes().iter().any(is);
    end.len() >= 6 && end.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')) && has(u8::is_ascii_digit) && has(u8::is_ascii_lowercase)
}

/// The text of a line that opens the page with all `count` worktrees.
pub(crate) fn all_text(count: usize) -> SharedString {
    format!("Show All {count}").into()
}

/// What a project shows below it.
#[derive(Default)]
pub(super) struct Below {
    pub items: Vec<Item>,
    /// How many worktrees there are.
    pub count: usize,
}

impl ProjectSidebar {
    /// Reads the repositories of all projects in the list again.
    pub(super) fn read_repositories(&mut self, cx: &mut Context<Self>) {
        let projects = self.members().into_iter().filter_map(|item| if let Item::Project(root) = item { Some(root) } else { None });
        let projects: Vec<MachinePathBuf> = projects.chain(self.closed.iter().cloned()).collect();
        for (machine, projects) in workers::by_machine(projects) {
            // The list alone doesn't connect to a server.
            if !workers::is_used(&machine, cx) {
                continue;
            }
            let request = ReadGitRepositories { folders: workers::folders(&projects), with_commits: false };
            let (read, of) = (workers::ask_on(&machine, request, cx), machine.clone());
            let reading = cx.spawn(async move |this, cx| {
                let Some(read) = read.await else { return };
                let read = projects.into_iter().zip(read).filter_map(|(root, read)| Some((Repository::of(&root, read?)?, root)));
                let read: HashMap<_, _> = read.map(|(repository, root)| (root, repository)).collect();
                this.update(cx, |this, cx| {
                    for (main, repository) in &read {
                        let of = GitWorktreeOf { shared: Some(workers::folder(&repository.shared)), main: Some(workers::folder(main)) };
                        let told = |worktree: &Worktree| OpenProjects::worktree_told(&worktree.root, Some(of.clone()), cx);
                        repository.worktrees.iter().for_each(told);
                    }
                    let others = this.repositories.iter().filter(|(root, _)| root.machine() != machine);
                    let repositories = others.map(|(root, repository)| (root.clone(), repository.clone())).chain(read).collect();
                    if this.repositories != repositories {
                        this.repositories = repositories;
                        this.relist(cx);
                    }
                })
                .ok();
            });
            self.reading.insert(of, reading);
        }
    }

    /// The own folder of the repository that the project at `root` is a worktree of.
    pub(super) fn main_of(&mut self, root: &MachinePath) -> Option<MachinePathBuf> {
        let known = self.mains.entry(root.to_owned());
        known.or_insert_with(|| crate::git::main_of(root)).clone()
    }

    /// Whether the project is a repository's own folder.
    pub(super) fn has_repository(&self, root: &MachinePath) -> bool {
        self.repositories.contains_key(root)
    }

    /// The folder that the worktrees of the project's repository share.
    pub(crate) fn shared_by_worktrees(&self, root: &MachinePath) -> Option<&MachinePath> {
        self.repositories.get(root).map(|repository| repository.shared.as_path())
    }

    /// Whether worktrees can be made of the project's repository: git may run in it, and it has a commit.
    pub(crate) fn can_have_worktrees(&self, root: &MachinePath) -> bool {
        self.repositories.get(root).is_some_and(|repository| repository.has_commits) && jolt_settings::trusted_projects::is_trusted(root)
    }

    /// The open worktrees of the repository in `main`.
    pub(super) fn open_worktrees<'a>(&'a self, main: &'a MachinePath) -> impl Iterator<Item = &'a Row> {
        self.rows.iter().filter(move |row| row.main.as_deref() == Some(main))
    }

    /// Whether the project, or a worktree below it, is open.
    pub(super) fn is_active(&self, root: &MachinePath) -> bool {
        self.row(root).is_some() || self.open_worktrees(root).next().is_some()
    }

    pub(super) fn worktree(&self, root: &MachinePath) -> Option<&Worktree> {
        self.repositories.values().flat_map(|repository| &repository.worktrees).find(|worktree| worktree.root == root)
    }

    /// The project that the worktree is below.
    pub(super) fn main_of_worktree(&self, root: &MachinePath) -> Option<&MachinePath> {
        if let Some(main) = self.row(root).and_then(|row| row.main.as_deref()) {
            return Some(main);
        }
        let has = |(_, repository): &(&MachinePathBuf, &Repository)| repository.worktrees.iter().any(|worktree| worktree.root == root);
        self.repositories.iter().find(has).map(|(main, _)| main.as_path())
    }

    /// The worktrees of the project at `main`, the open ones first.
    pub(super) fn all_worktrees(&self, main: &MachinePath) -> Vec<MachinePathBuf> {
        let open: Vec<_> = self.open_worktrees(main).map(|row| row.root.clone()).collect();
        let known = self.repositories.get(main).map(|repository| repository.worktrees.as_slice()).unwrap_or_default();
        let closed: Vec<_> = known.iter().map(|worktree| &worktree.root).filter(|root| !open.contains(root)).cloned().collect();
        open.into_iter().chain(closed).collect()
    }

    /// The lines below a project.
    pub(super) fn below(&self, item: &Item) -> Below {
        let Item::Project(main) = item else { return Below::default() };
        if self.found.is_some() { Below::default() } else { self.worktree_lines(main) }
    }

    /// The lines of a project's worktrees.
    pub(super) fn worktree_lines(&self, main: &MachinePathBuf) -> Below {
        let all = self.all_worktrees(main);
        let count = all.len();
        let most = SHOWN.max(self.open_worktrees(main).count());
        let mut items: Vec<_> = all.into_iter().take(most).map(Item::Worktree).collect();
        items.extend((count > most).then(|| Item::MoreWorktrees(main.clone())));
        Below { items, count }
    }

    pub(super) fn node(&self, item: Item) -> TreeNode<Item> {
        if let Item::Group(id) = item {
            return self.group_node(id);
        }
        let below = self.below(&item).items;
        if below.is_empty() { TreeNode::leaf(item) } else { TreeNode::branch(item, below.into_iter().map(TreeNode::leaf).collect()) }
    }

    /// The line of the page with all worktrees of `main`: one below the project, or else the project's own.
    pub(super) fn line_of_worktrees(&self, main: &MachinePath) -> Item {
        let more = Item::MoreWorktrees(main.to_owned());
        if self.is_open && self.worktree_lines(&main.to_owned()).items.contains(&more) { more } else { Item::Project(main.to_owned()) }
    }

    /// Shows the worktrees below a project that isn't in the tree yet, too.
    pub(super) fn expand_project(&mut self, main: &MachinePath, cx: &mut Context<Self>) {
        if self.expanded.insert(main.to_owned()) {
            store_expanded(&self.expanded);
        }
        let item = Item::Project(main.to_owned());
        self.tree.update(cx, |tree, cx| tree.expand_all_of([item], cx));
    }

    pub(super) fn is_expanded(&self, main: &MachinePath) -> bool {
        self.expanded.contains(main)
    }

    /// Shows the worktrees below a project, or takes them back.
    pub(crate) fn toggle_expanded(&mut self, main: &MachinePath, cx: &mut Context<Self>) {
        if !self.expanded.remove(main) {
            return self.expand_project(main, cx);
        }
        store_expanded(&self.expanded);
        self.tree.update(cx, |tree, cx| tree.set_expanded(Item::Project(main.to_owned()), false, cx));
    }

    /// The user has expanded or collapsed a line.
    pub(super) fn expansion_changed(&mut self, item: &Item, cx: &mut Context<Self>) {
        let tree = self.tree.read(cx);
        // What is below a collapsed line collapses with it.
        if self.is_shut(&self.machine_of(item), cx) || self.above(item).iter().any(|line| !tree.is_expanded(line)) {
            return;
        }
        let is_expanded = tree.is_expanded(item);
        match item {
            &Item::Group(id) => self.set_collapsed(id, !is_expanded, cx),
            Item::Project(root) => {
                let changed = if is_expanded { self.expanded.insert(root.clone()) } else { self.expanded.remove(root) };
                if changed {
                    store_expanded(&self.expanded);
                }
            }
            _ => {}
        }
        if is_expanded {
            self.expand_stored(cx);
        }
        self.mark_front(cx);
    }

    /// Expands the lines that the user had expanded, which one over them had collapsed.
    pub(super) fn expand_stored(&self, cx: &mut Context<Self>) {
        let groups = self.groups.in_order().into_iter().filter(|group| !group.collapsed).map(|group| Item::Group(group.id));
        let expanded: Vec<_> = groups.chain(self.expanded.iter().cloned().map(Item::Project)).collect();
        self.tree.update(cx, |tree, cx| tree.expand_all_of(expanded, cx));
    }

    /// The branch that shows after a project's name.
    pub(super) fn branch_of(&self, root: &MachinePath) -> Option<SharedString> {
        self.row(root).and_then(|row| row.branch.clone()).or_else(|| self.read_branch(root))
    }

    /// The branch of a project that is closed or in safe mode, too.
    pub(super) fn read_branch(&self, root: &MachinePath) -> Option<SharedString> {
        self.repositories.get(root).map(|repository| &repository.branch).or_else(|| Some(&self.worktree(root)?.branch))?.clone()
    }

    /// The branch that a worktree has checked out.
    pub(super) fn branch_of_worktree(&self, root: &MachinePath) -> Option<SharedString> {
        self.row(root).and_then(|row| row.branch.clone()).or_else(|| self.read_branch(root))
    }

    pub(super) fn show_worktree_menu(
        &mut self,
        root: MachinePathBuf,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let item = |id: &'static str, text: &'static str| MenuEntry::Item(MenuItem::new(id, text));
        let main = self.main_of_worktree(&root).map(MachinePath::to_owned);
        let mut delete = MenuItem::new("delete", "Delete Worktree\u{2026}");
        delete.set_enabled(main.as_deref().is_some_and(|main| self.can_have_worktrees(main)));
        let mut entries = vec![
            if self.row(&root).is_some() { item("close", "Close") } else { item("open", "Open") },
            MenuEntry::Separator,
            item("CopyAbsolutePath", "Copy Path"),
        ];
        entries.extend(context_menus::reveal_entry(&root));
        entries.extend([MenuEntry::Separator, MenuEntry::Item(delete)]);
        let chosen = move |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| match id.as_ref() {
            "open" => this.open_item(&Item::Worktree(root.clone()), window, cx),
            "close" => projects_window::close_projects(vec![root.clone()], cx),
            "CopyAbsolutePath" => jolt_ui::clipboard::write(root.display().to_string(), cx),
            "RevealIn" => context_menus::reveal(&root, cx),
            "delete" => main.iter().for_each(|main| worktree_operations::delete_worktree(main.clone(), root.clone(), cx)),
            _ => {}
        };
        ContextMenu::show(self, |this| &mut this.menu, entries, position, chosen, window, cx);
    }
}

pub(super) fn stored_expanded() -> BTreeSet<MachinePathBuf> {
    let stored = AppProperties::get(EXPANDED);
    let roots = stored.as_ref().and_then(|stored| stored.as_array()).map(Vec::as_slice).unwrap_or_default();
    roots.iter().filter_map(|root| Some(MachinePathBuf::from(root.as_str()?))).collect()
}

fn store_expanded(expanded: &BTreeSet<MachinePathBuf>) {
    AppProperties::set(EXPANDED, expanded.iter().map(|root| root.to_string_lossy()).collect());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_names_are_known_by_their_end() {
        for name in ["worktree-agent-a074cbb1", "agent/0d6e51f8", "x_5e02d9"] {
            assert!(is_generated(name), "{name}");
        }
        for name in ["main", "fix-facade", "release-20261229", "a1b2c", "fix-the-entry-list", "v2-beta", ""] {
            assert!(!is_generated(name), "{name}");
        }
    }
}
