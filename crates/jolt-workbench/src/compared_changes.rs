// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/vcs/CompareWithLocalDialog.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/SimpleAsyncChangesBrowser.java
// - platform/dvcs-impl/src/com/intellij/dvcs/ui/CompareBranchesDiffPanel.java
// - plugins/git4idea/backend/src/branch/GitShowDiffWithBranchPanel.kt
// - plugins/git4idea/backend/src/log/GitLogDiffHandler.java

//! What the Changes tool window shows of a comparison: the files that differ between two commits, or between a commit, a branch or a tag and those on the disk.

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Task, Window, div, prelude::*,
};
use jolt_git::{Change, FileStatus};
use jolt_ui::action_toolbar::ActionToolbar;
use jolt_ui::documentation_pane::HtmlPane;
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::notification_balloon::escape_html;
use jolt_ui::popup_menu::{ActionKeystrokes, ActionShortcuts, ActionTexts, MenuEntry, MenuItem};
use jolt_ui::{ActionButton, ActiveTheme as _};
use jolt_util::machine_path::MachinePathBuf;

use crate::change_diff::{ChangeRequest, short_hash};
use crate::change_patches::WantedVersion;
use crate::changes_tree::{ChangesTree, ChangesTreeEvent, ChangesTreeOptions, OPEN_PREVIEW, TreeKind, browser_toolbar, under_toolbar};
use crate::changes_window::ChangesContentEvent;
use crate::commit_view::PreviewChange;
use crate::context_menus::{CREATE_PATCH, action_icon, diff_items};
use crate::git::Repository;
use crate::loading_changes::LoadingChanges;
use crate::main_menu::message;
use crate::project_view::file_icon_for;
use crate::stage_tree::{self, Grouping, Node, Place};

const GIT: &str = "messages.GitBundle";
const VCS: &str = "messages.VcsBundle";
const DVCS: &str = "messages.DvcsBundle";
pub(crate) const REFRESH: &str = "Refresh";
pub(crate) const GET: &str = "Vcs.GetVersion";
/// `GitLogDiffHandler.getTitleForPaths`.
const PATHS_LENGTH: usize = 100;

/// The label's border (`CompareBranchesDiffPanel.myLabel`).
const LABEL_BORDER: gpui::Edges<f32> = gpui::Edges { top: 0., right: 12., bottom: 0., left: 12. };
/// `GitVcsOptions.isSwapSidesInCompareBranches`.
const SWAP_KEY: &str = "Git.Settings.swapSidesInCompareBranches";

#[derive(Clone)]
pub(crate) struct Comparison {
    pub repository: Repository,
    pub of: Compared,
}

#[derive(Clone, Debug)]
pub(crate) enum Compared {
    /// A commit's files with those of another, or with the ones on the disk.
    Commits {
        from: String,
        to: Option<String>,
        /// The files and folders to compare, from the repository's root; none for all.
        paths: Option<Vec<String>>,
    },
    /// The files on the disk, for which the branch or commit `checked_out` stands, with those of a branch or tag.
    Branch { revision: String, name: String, checked_out: String },
}

impl Comparison {
    pub fn is_with_local(&self) -> bool {
        !matches!(&self.of, Compared::Commits { to: Some(_), .. })
    }

    pub fn is_with_branch(&self) -> bool {
        matches!(&self.of, Compared::Branch { .. })
    }

    pub fn title(&self, cx: &App) -> SharedString {
        let (from, to, paths) = match &self.of {
            Compared::Commits { from, to, paths } => (short_hash(from), to, paths),
            Compared::Branch { name, .. } => return message(GIT, "show.diff.between.dialog.title", &[name], cx).into(),
        };
        let to = match to {
            Some(to) => short_hash(to).to_owned(),
            None => message(GIT, "git.log.diff.handler.local.version.name", &[], cx),
        };
        let title = "git.log.diff.handler.changes.between.revisions";
        match paths {
            Some(paths) => {
                let paths = jolt_ui::strings::shorten_text_with_symbol(&paths.join(", "), PATHS_LENGTH, 0, "...");
                message(GIT, &format!("{title}.in.paths.title"), &[from, &to, &paths], cx).into()
            }
            None => message(GIT, &format!("{title}.title"), &[from, &to], cx).into(),
        }
    }

    /// The changes from the commit, and which that is.
    async fn read(&self) -> jolt_git::Result<(String, Vec<Change>)> {
        match &self.of {
            Compared::Commits { from, to, paths } => {
                let changes = self.repository.differences(from, to.as_deref(), paths.as_deref().unwrap_or_default()).await;
                changes.map(|changes| (from.clone(), changes))
            }
            Compared::Branch { revision, name, .. } => {
                // `GitChangeUtils.resolveReference`.
                let commit = self.repository.resolve(revision).await;
                let commit = commit.ok_or_else(|| jolt_git::Error(format!("Can not resolve reference {name}")))?;
                let changes = self.repository.differences(&commit, None, &[]).await?;
                Ok((commit, changes))
            }
        }
    }
}

/// The change back.
fn reversed(change: &Change) -> Change {
    let status = match change.status {
        FileStatus::Added => FileStatus::Deleted,
        FileStatus::Deleted => FileStatus::Added,
        status => status,
    };
    match &change.old_path {
        Some(old) => Change { path: old.clone(), status, old_path: Some(change.path.clone()) },
        None => Change { status, ..change.clone() },
    }
}

/// The tool window's content (`MyLoadingChangesPanel`).
pub(crate) struct ComparedChanges {
    of: Comparison,
    project: MachinePathBuf,
    /// The commit whose files are compared, once they have been read.
    from: Option<String>,
    /// As they show: a branch's are from the files on the disk to its own, unless the sides are swapped.
    changes: Vec<Change>,
    swapped: bool,
    tree: Entity<ChangesTree>,
    loading: LoadingChanges,
    reading: Option<Task<()>>,
}

impl EventEmitter<ChangesContentEvent> for ComparedChanges {}

impl Focusable for ComparedChanges {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.tree.focus_handle(cx)
    }
}

impl ComparedChanges {
    pub fn tree(&self) -> &Entity<ChangesTree> {
        &self.tree
    }

    pub fn new(of: Comparison, project: MachinePathBuf, cx: &mut Context<Self>) -> Self {
        let options = ChangesTreeOptions {
            kind: TreeKind::Browser,
            project: project.clone(),
            icon: file_icon_for,
            inclusion: None,
            actions: &["Diff.ShowDiff", OPEN_PREVIEW, "Diff.ShowStandaloneDiff", "EditSource"],
            opens: true,
        };
        let tree = cx.new(|cx| ChangesTree::new(options, cx));
        cx.subscribe(&tree, |_, _, event: &ChangesTreeEvent, cx| {
            if let Some(event) = ChangesContentEvent::of_tree(event) {
                cx.emit(event);
            }
            cx.notify();
        })
        .detach();
        if of.is_with_branch() {
            tree.update(cx, |tree, cx| tree.set_empty_text(None, cx));
        }
        let swapped = jolt_settings::ProjectProperties::get(&project, SWAP_KEY).and_then(|on| on.as_bool()).unwrap_or_default();
        Self { of, project, from: None, changes: Vec::new(), swapped, tree, loading: LoadingChanges::new(cx), reading: None }
    }

    pub fn of(&self) -> &Comparison {
        &self.of
    }

    /// `loadChangesInBackground`.
    pub fn read(&mut self, cx: &mut Context<Self>) {
        let of = self.of.clone();
        let changes = cx.background_spawn(async move { of.read().await });
        self.loading.start(|this: &mut Self| &mut this.loading, cx);
        self.reading = Some(cx.spawn(async move |this, cx| {
            let changes = changes.await;
            this.update(cx, |this, cx| this.show(changes, cx)).ok();
        }));
    }

    fn show(&mut self, read: jolt_git::Result<(String, Vec<Change>)>, cx: &mut Context<Self>) {
        self.reading = None;
        self.loading.stop(None, cx);
        match read {
            Ok((from, changes)) => {
                self.from = Some(from);
                self.changes = if self.is_reversed() { changes.iter().map(reversed).collect() } else { changes };
                if self.of.is_with_branch() {
                    // `show.diff.between.dialog.no.differences.empty.text`.
                    self.tree.update(cx, |tree, cx| tree.set_empty_text(Some("No differences".into()), cx));
                }
            }
            Err(error) => {
                log::warn!("cannot compare {:?}: {error}", self.of.of);
                let error = error.presentable();
                if let Compared::Branch { name, .. } = &self.of.of {
                    let text = message(GIT, "show.diff.between.dialog.could.not.load.diff.with.branch.error", &[name, &error], cx);
                    cx.emit(ChangesContentEvent::Failed(text.into()));
                    return cx.notify();
                }
                self.loading.stop(Some(error.into()), cx);
                self.changes = Vec::new();
            }
        }
        let (place, build) = self.nodes();
        self.tree.update(cx, |tree, cx| tree.set_nodes_keeping_state(place, build, cx));
        cx.notify();
    }

    fn nodes(&self) -> (Place, impl Fn(&Place, Grouping) -> Vec<Node> + use<>) {
        let changes = self.changes.clone();
        let build = move |place: &Place, grouping| stage_tree::commit_changes(&changes, place, grouping);
        (Place::new(self.of.repository.root(), &self.project), build)
    }

    /// Whether the files on the disk are the left ones, as for a branch whose sides aren't swapped.
    fn is_reversed(&self) -> bool {
        self.of.is_with_branch() && !self.swapped
    }

    /// `CompareBranchesDiffPanel.swapSides`: the files that were selected stay so (`OnSwapSidesTreeStateStrategy`).
    fn swap(&mut self, cx: &mut Context<Self>) {
        self.swapped = !self.swapped;
        jolt_settings::ProjectProperties::set(&self.project, SWAP_KEY, self.swapped.into());
        let selected: Vec<MachinePathBuf> = self.tree.read(cx).selected_files(cx).iter().map(|file| file.path.clone()).collect();
        let is_selected = |change: &&Change| selected.iter().any(|path| *path == change.path);
        let selected: Vec<MachinePathBuf> = self.changes.iter().filter(is_selected).map(|change| reversed(change).path.into()).collect();
        self.changes = self.changes.iter().map(reversed).collect();
        let (place, build) = self.nodes();
        self.tree.update(cx, |tree, cx| {
            tree.set_nodes(place, build, cx);
            if selected.is_empty() { tree.reset_state(cx) } else { tree.select_files(&selected, cx) }
        });
        cx.notify();
    }

    fn request(&self, change: &Change) -> Option<ChangeRequest> {
        let (root, from) = (self.of.repository.root(), self.from.as_deref()?);
        let with_local = |change| ChangeRequest { is_with_local: true, ..ChangeRequest::local(root, change, Some(from)) };
        Some(match &self.of.of {
            Compared::Commits { to: Some(to), .. } => ChangeRequest::committed(root, change, to, Some(from)),
            _ if self.is_reversed() => with_local(&reversed(change)).swapped(),
            _ => with_local(change),
        })
    }

    fn requests(&self, files: &[&stage_tree::FileEntry]) -> Vec<ChangeRequest> {
        let change = |file: &&stage_tree::FileEntry| self.changes.iter().find(|change| change.path == file.path);
        files.iter().filter_map(change).filter_map(|change| self.request(change)).collect()
    }

    /// The selected changes.
    pub fn selected(&self, cx: &App) -> Vec<ChangeRequest> {
        self.requests(&self.tree.read(cx).selected_files(cx))
    }

    /// The selected files as the commit has them, under the names they have there (`GetVersionActionProvider`).
    pub fn wanted_versions(&self, cx: &App) -> Vec<WantedVersion> {
        let wanted = |change: ChangeRequest| {
            let change = if self.is_reversed() { change.swapped() } else { change };
            let path = change.path()?.to_owned();
            let moves_back = change.before.as_ref().is_some_and(|(_, before)| *before != path);
            Some(WantedVersion { path, version: change.before, moves_back })
        };
        self.selected(cx).into_iter().filter_map(wanted).collect()
    }

    /// What getting them asks under, for a branch.
    pub fn get_title(&self, cx: &App) -> Option<SharedString> {
        let Compared::Branch { name, .. } = &self.of.of else { return None };
        Some(message(DVCS, "compare.branches.diff.panel.get.from.branch.title", &[name], cx).into())
    }

    /// The selected changes, or all (`VcsDataKeys.CHANGES`).
    pub fn selected_or_all(&self, cx: &App) -> Vec<ChangeRequest> {
        let selected = self.selected(cx);
        if selected.is_empty() { self.requests(&self.tree.read(cx).all_files()) } else { selected }
    }

    /// What a comparison goes through, and where it starts.
    pub fn chain(&self, cx: &App) -> (Vec<ChangeRequest>, usize) {
        let (files, index) = self.tree.read(cx).selection_or_all(cx);
        (self.requests(&files), index)
    }

    pub fn preview_change(&self, from_refresh: bool, cx: &App) -> PreviewChange {
        let (chain, index) = self.chain(cx);
        PreviewChange { chain, index, has_one_selected: self.tree.read(cx).selected_files(cx).len() == 1, from_refresh }
    }

    /// The comparison's tab went on to another file.
    pub fn select_shown(&mut self, request: &ChangeRequest, cx: &mut Context<Self>) {
        let shown = self.changes.iter().find(|change| self.request(change).is_some_and(|shown| shown.is_same_change(request)));
        if let Some(path) = shown.map(|change| change.path.clone()) {
            self.tree.update(cx, |tree, cx| tree.select_shown(|file| file.path == path, cx));
        }
    }

    pub fn can_perform(&self, id: &str, cx: &App) -> bool {
        match id {
            "Diff.ShowDiff" | CREATE_PATCH => !self.changes.is_empty(),
            GET => self.has_get() && !self.tree.read(cx).selected_files(cx).is_empty(),
            _ => true,
        }
    }

    fn refreshes(&self) -> bool {
        self.of.is_with_local() && !self.of.is_with_branch()
    }

    /// Whether the files can be brought back; those of a branch once they have been read.
    fn has_get(&self) -> bool {
        self.of.is_with_local() && !(self.of.is_with_branch() && self.from.is_none())
    }

    fn get_text(&self, cx: &App) -> SharedString {
        match &self.of.of {
            Compared::Branch { .. } => message(DVCS, "compare.branches.diff.panel.get.from.branch.action", &[], cx).into(),
            Compared::Commits { .. } => ActionTexts::text(GET, None, cx).unwrap_or_default(),
        }
    }

    /// `CompareBranchesDiffPanel.updateLabelText`.
    fn label(&self, cx: &mut Context<Self>) -> Option<HtmlPane> {
        let Compared::Branch { name, checked_out, .. } = &self.of.of else { return None };
        let (key, sides) = match self.swapped {
            true => ("diff.between.files.in.branch.and.current.working.tree.on.branch", [name, checked_out]),
            false => ("difference.between.current.working.tree.on.branch.and.files.in.branch", [checked_out, name]),
        };
        let [first, second] = sides.map(|side| format!("<b><code>{}</code></b>", escape_html(side)));
        let text = message(DVCS, &format!("compare.branches.diff.panel.{key}"), &[&first, &second], cx);
        let swap = message(DVCS, "compare.branches.diff.panel.swap.branches", &[], cx);
        let view = cx.weak_entity();
        let label = HtmlPane::new(format!("{text}\u{2003}<a href=\"\">{swap}</a>"), move |_, _, cx| {
            view.update(cx, |view, cx| view.swap(cx)).ok();
        });
        Some(label.border(LABEL_BORDER).enabled(self.from.is_some()))
    }

    /// `MyChangesBrowser.createPopupMenuActions`.
    pub fn menu(&self, cx: &App) -> Vec<MenuEntry> {
        let mut entries = diff_items(self.can_perform("Diff.ShowDiff", cx), cx);
        let has = |id: &&str| if *id == GET { self.has_get() } else { !self.of.is_with_branch() };
        entries.extend([CREATE_PATCH, GET].into_iter().filter(has).map(|id| {
            let text = if id == GET { self.get_text(cx) } else { ActionTexts::text(id, None, cx).unwrap_or_default() };
            let mut item = MenuItem::new(id, text);
            item.shortcut = ActionShortcuts::text(id, cx);
            // As `VcsActions.xml` gives them.
            item.icon = action_icon(if id == GET { "AllIcons.Actions.Download" } else { "AllIcons.Vcs.Patch" });
            item.set_enabled(self.can_perform(id, cx));
            MenuEntry::Item(item)
        }));
        entries
    }
}

impl Render for ComparedChanges {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.weak_entity();
        let perform = |id: &'static str| {
            let view = view.clone();
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                view.update(cx, |_, cx| cx.emit(ChangesContentEvent::Perform(id.into()))).ok();
            }
        };
        let refreshes = self.refreshes();
        let text = |key: &str| message(VCS, &format!("action.{key}.refresh.compare.with.local.panel"), &[], cx);
        let toolbar = ActionToolbar::new("compared-changes-toolbar")
            .when(refreshes, |toolbar| {
                let help = HelpTooltip::new(text("name")).shortcut(ActionShortcuts::text(REFRESH, cx));
                toolbar.button(ActionButton::new("compared-refresh", "expui/general/refresh.svg").help(help).on_click(perform(REFRESH)))
            })
            .button(
                ActionButton::new("compared-diff", "expui/vcs/diff.svg")
                    .action("Diff.ShowDiff", None)
                    .disabled(!self.can_perform("Diff.ShowDiff", cx))
                    .on_click(perform("Diff.ShowDiff")),
            )
            .when(self.has_get(), |toolbar| {
                toolbar.button(
                    ActionButton::new("compared-get", "expui/general/download.svg")
                        .help(HelpTooltip::new(self.get_text(cx)).shortcut(ActionShortcuts::text(GET, cx)))
                        .disabled(!self.can_perform(GET, cx))
                        .on_click(perform(GET)),
                )
            })
            .separator();
        let toolbar = browser_toolbar(toolbar, &self.tree, None, cx);
        // `hideViewerBorder` leaves a plain line, whether scrolled or not.
        let tree = under_toolbar(self.tree.clone(), true, cx.theme());
        let browser = div().size_full().flex().flex_col().children(self.label(cx)).child(toolbar).child(tree);
        self.loading.render(browser, window, cx).on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
            if this.refreshes() && ActionKeystrokes::matches(REFRESH, &event.keystroke, cx) {
                cx.stop_propagation();
                cx.emit(ChangesContentEvent::Perform(REFRESH.into()));
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use jolt_util::machine_path::MachinePath;
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::TestAppContext;
    use jolt_git::FileStatus;

    use super::*;
    use crate::change_diff::Revision;
    use crate::changes_window::{ChangesWindow, ChangesWindowEvent, ShownChanges};
    use crate::contents::ContentManager as _;
    use crate::test_support::{commit, git, load_texts, repository};

    type Performed = Rc<RefCell<Vec<ChangesContentEvent>>>;

    fn shown(views: &Entity<ChangesWindow>, cx: &TestAppContext) -> Entity<ComparedChanges> {
        cx.read(|cx| match views.read(cx).shown(cx) {
            Some(ShownChanges::Compared(view)) => view.clone(),
            _ => panic!("no comparison"),
        })
    }

    fn read(views: &Entity<ChangesWindow>, cx: &mut TestAppContext) -> Vec<String> {
        let view = shown(views, cx);
        view.update(cx, |view, cx| view.read(cx));
        cx.run_until_parked();
        cx.read(|cx| view.read(cx).tree.read(cx).all_files().iter().map(|file| file.path.to_string_lossy().replace('\\', "/")).collect())
    }

    #[gpui::test]
    fn compares_commits_and_the_files_on_the_disk(cx: &mut TestAppContext) {
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            load_texts(cx);
        });
        let (folder, repository) = repository(&[("a", "one\n"), ("in/b", "b\n"), ("old", "1\n2\n3\n4\n5\n6\n")]);
        let at = crate::test_support::on_worker(&repository, cx);
        let root = MachinePathBuf::from(repository.root());
        jolt_settings::ProjectProperties::keep_in_memory(&root);
        let first = git(MachinePath::new(folder.path()), &["rev-parse", "HEAD"]).trim().to_owned();
        commit(MachinePath::new(folder.path()), &[("a", "two\n"), ("in/c", "c\n")], "second");
        let second = git(MachinePath::new(folder.path()), &["rev-parse", "HEAD"]).trim().to_owned();
        let views = cx.new(|cx| ChangesWindow::new(&root, cx));
        let events = Performed::default();
        let heard = events.clone();
        let _events = cx.update(|cx| {
            cx.subscribe(&views, move |_, event, _| {
                if let ChangesWindowEvent::Content(_, event) = event {
                    heard.borrow_mut().push(event.clone());
                }
            })
        });
        let compare = |from: &str, to: Option<&str>, paths: Option<&[&str]>, cx: &mut TestAppContext| {
            let paths = paths.map(|paths| paths.iter().map(|path| (*path).to_owned()).collect());
            let of = Compared::Commits { from: from.to_owned(), to: to.map(str::to_owned), paths };
            views.update(cx, |views, cx| views.compare(Comparison { repository: at.clone(), of }, cx));
            let files = read(&views, cx);
            (cx.read(|cx| views.read(cx).contents().tabs[0].title.to_string()), files)
        };
        let (first_hash, second_hash) = (short_hash(&first).to_owned(), short_hash(&second).to_owned());

        let (title, files) = compare(&first, Some(&second), None, cx);
        assert_eq!(title, format!("Changes Between {first_hash} and {second_hash}"));
        assert_eq!(files, ["in/c", "a"]);
        cx.read(|cx| {
            let Some(ShownChanges::Compared(view)) = views.read(cx).shown(cx) else { panic!("no comparison") };
            let view = view.read(cx);
            assert!(!view.can_perform(GET, cx) && view.can_perform("Diff.ShowDiff", cx));
            assert!(!view.menu(cx).iter().any(|entry| matches!(entry, MenuEntry::Item(item) if item.id == GET)));
            let request = &view.chain(cx).0[1];
            assert_eq!(request.before, Some((Revision::Commit(first.clone()), root.join("a"))));
            assert_eq!(request.after, Some((Revision::Commit(second.clone()), root.join("a"))));
        });

        // Only some paths, and with the files on the disk, of which git doesn't know the new ones.
        std::fs::rename(root.join("old").as_local().unwrap(), root.join("in/new").as_local().unwrap()).unwrap();
        std::fs::write(root.join("unknown").as_local().unwrap(), "x\n").unwrap();
        git(MachinePath::new(folder.path()), &["add", "-A", "old", "in/new"]);
        let (title, files) = compare(&second, None, Some(&["in", "a"]), cx);
        assert_eq!(title, format!("Changes Between {second_hash} and local version in in, a"));
        assert_eq!(files, ["in/new"]);
        let (_, files) = compare(&second, None, None, cx);
        assert_eq!(files, ["in/new"]);
        let view = shown(&views, cx);
        cx.read(|cx| {
            let change = &view.read(cx).changes[0];
            assert_eq!((change.status, change.old_path.as_deref()), (FileStatus::Modified, Some(std::path::Path::new("old"))));
            let request = &view.read(cx).chain(cx).0[0];
            assert_eq!(request.before, Some((Revision::Commit(second.clone()), root.join("old"))));
            assert_eq!(request.after, Some((Revision::Local, root.join("in/new"))));
            assert!(!view.read(cx).can_perform(GET, cx), "nothing is selected");
        });

        // Reading them again keeps the selection.
        view.update(cx, |view, cx| view.tree.update(cx, |tree, cx| tree.select_files(&["in/new"], cx)));
        cx.run_until_parked();
        assert!(matches!(events.borrow_mut().pop(), Some(ChangesContentEvent::SelectionChanged { from_refresh: false })));
        std::fs::write(root.join("a").as_local().unwrap(), "three\n").unwrap();
        assert_eq!(read(&views, cx), ["in/new", "a"]);
        cx.read(|cx| {
            let view = view.read(cx);
            assert!(view.can_perform(GET, cx));
            assert_eq!(view.selected(cx).len(), 1);
            assert_eq!(view.chain(cx).1, 0);
            assert_eq!(view.selected_or_all(cx).len(), 1);
        });

        // A branch's, from the files on the disk to its own at first.
        git(MachinePath::new(folder.path()), &["branch", "other", &first]);
        let of = Compared::Branch { revision: "refs/heads/other".into(), name: "other".into(), checked_out: "main".into() };
        views.update(cx, |views, cx| views.compare(Comparison { repository: at.clone(), of: of.clone() }, cx));
        let view = shown(&views, cx);
        assert!(!cx.read(|cx| view.read(cx).has_get()), "nothing has been read");
        assert_eq!(read(&views, cx), ["in/c", "a", "old"]);
        assert_eq!(cx.read(|cx| views.read(cx).contents().tabs[0].title.to_string()), "Changes Between other and Current Working Tree");
        let side = |request: &ChangeRequest| {
            let name = |side: &Option<(Revision, MachinePathBuf)>| {
                let (revision, path) = side.as_ref()?;
                let path = path.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
                Some(format!("{} {path}", if *revision == Revision::Local { "local" } else { "commit" }))
            };
            (name(&request.before).unwrap_or_default(), name(&request.after).unwrap_or_default())
        };
        let sides = |cx: &TestAppContext| cx.read(|cx| view.read(cx).chain(cx).0.iter().map(side).collect::<Vec<_>>());
        let pair = |before: &str, after: &str| (before.to_owned(), after.to_owned());
        assert_eq!(sides(cx), [pair("local in/c", ""), pair("local a", "commit a"), pair("local in/new", "commit old")]);
        view.update(cx, |view, cx| view.tree.update(cx, |tree, cx| tree.select_files(&["old", "in/c"], cx)));
        let wanted = |cx: &TestAppContext| {
            let files = cx.read(|cx| view.read(cx).wanted_versions(cx));
            let relative = |path: &MachinePath| path.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
            let file = |file: WantedVersion| (relative(&file.path), file.version.map(|(_, path)| relative(&path)), file.moves_back);
            let mut files: Vec<_> = files.into_iter().map(file).collect();
            files.sort();
            files
        };
        let expected = [("in/c".to_owned(), None, false), ("in/new".to_owned(), Some("old".to_owned()), true)];
        assert_eq!(wanted(cx), expected);
        // Swapping the sides keeps what is selected, and is remembered.
        view.update(cx, |view, cx| view.swap(cx));
        cx.run_until_parked();
        assert_eq!(wanted(cx), expected);
        view.update(cx, |view, cx| view.tree.update(cx, |tree, cx| tree.select_files(&["a"], cx)));
        let swapped = [pair("", "local in/c"), pair("commit old", "local in/new"), pair("commit a", "local a")];
        assert_eq!(sides(cx), swapped);
        views.update(cx, |views, cx| views.compare(Comparison { repository: at.clone(), of }, cx));
        assert_eq!(read(&views, cx), ["in/c", "in/new", "a"]);
        view.update(cx, |view, cx| view.swap(cx));
        let of = Compared::Branch { revision: "refs/heads/gone".into(), name: "gone".into(), checked_out: "main".into() };
        views.update(cx, |views, cx| views.compare(Comparison { repository: at.clone(), of }, cx));
        assert!(read(&views, cx).is_empty());
        let failed = events.borrow_mut().pop();
        assert!(matches!(failed, Some(ChangesContentEvent::Failed(text)) if text.starts_with("Could not load diff with gone: ")));

        // What can't be read is told, over an empty list.
        let (_, files) = compare("0123456789012345678901234567890123456789", None, None, cx);
        assert!(files.is_empty());
        let view = shown(&views, cx);
        assert!(cx.read(|cx| view.read(cx).loading.error().is_some()));
    }
}
