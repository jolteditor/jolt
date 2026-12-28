// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/vcs/CompareWithLocalDialog.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/impl/ChangesBrowserToolWindow.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/browser/LoadingChangesPanel.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/SimpleAsyncChangesBrowser.java
// - plugins/git4idea/backend/src/log/GitLogDiffHandler.java

//! The Changes tool window: the files that differ between two commits, or between a commit and those on the disk.

use std::path::{Path, PathBuf};

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, ParentElement as _, Pixels, Point, Render,
    ScrollHandle, SharedString, Styled as _, Task, Window, div, prelude::*, px,
};
use jolt_git::{Change, Repository};
use jolt_ui::action_toolbar::ActionToolbar;
use jolt_ui::copyable_label::CopyableLabel;
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::loading_decorator::{DEFAULT_DELAY, LoadingDecorator, LoadingPlace};
use jolt_ui::popup_menu::{ActionKeystrokes, ActionShortcuts, ActionTexts, MenuEntry, MenuItem};
use jolt_ui::scrollbar::{self, Scrollbar};
use jolt_ui::{ActionButton, ActiveTheme as _};

use crate::change_diff::{ChangeRequest, short_hash};
use crate::changes_tree::{ChangesTree, ChangesTreeEvent, ChangesTreeOptions, OPEN_PREVIEW, TreeKind, browser_toolbar, under_toolbar};
use crate::commit_view::PreviewChange;
use crate::contents::{Content, ContentManager, Contents};
use crate::context_menus::{CREATE_PATCH, diff_items};
use crate::main_menu::message;
use crate::project_view::file_icon_for;
use crate::stage_tree::{self, Place};

const GIT: &str = "messages.GitBundle";
const VCS: &str = "messages.VcsBundle";
pub(crate) const REFRESH: &str = "Refresh";
pub(crate) const GET: &str = "Vcs.GetVersion";
/// `LoadingChangesPanel`'s `FixedSizeScrollPanel`.
const ERROR_HEIGHT: f32 = 100.;
/// `GitLogDiffHandler.getTitleForPaths`.
const PATHS_LENGTH: usize = 100;

/// What is compared: a commit's files with those of another, or with the ones on the disk.
#[derive(Clone)]
pub(crate) struct Comparison {
    pub repository: Repository,
    pub from: String,
    pub to: Option<String>,
    /// The files and folders to compare, from the repository's root; none for all.
    pub paths: Option<Vec<String>>,
}

impl Comparison {
    pub fn is_with_local(&self) -> bool {
        self.to.is_none()
    }

    fn title(&self, cx: &App) -> SharedString {
        let from = short_hash(&self.from);
        let to = match &self.to {
            Some(to) => short_hash(to).to_owned(),
            None => message(GIT, "git.log.diff.handler.local.version.name", &[], cx),
        };
        let title = "git.log.diff.handler.changes.between.revisions";
        match &self.paths {
            Some(paths) => {
                let paths = jolt_ui::strings::shorten_text_with_symbol(&paths.join(", "), PATHS_LENGTH, 0, "...");
                message(GIT, &format!("{title}.in.paths.title"), &[from, &to, &paths], cx).into()
            }
            None => message(GIT, &format!("{title}.title"), &[from, &to], cx).into(),
        }
    }

    fn read(&self) -> jolt_git::Result<Vec<Change>> {
        self.repository.differences(&self.from, self.to.as_deref(), self.paths.as_deref().unwrap_or_default())
    }

    fn request(&self, change: &Change) -> ChangeRequest {
        let root = self.repository.root();
        match &self.to {
            Some(to) => ChangeRequest::committed(root, change, to, Some(&self.from)),
            None => ChangeRequest { is_with_local: true, ..ChangeRequest::local(root, change, Some(&self.from)) },
        }
    }
}

#[derive(Clone)]
pub(crate) enum ComparedChangesEvent {
    ContextMenu(Point<Pixels>),
    /// One of its actions, from the toolbar, the menu or the keyboard.
    Perform(SharedString),
    /// The comparison's tab is to follow the selection.
    SelectionChanged {
        from_refresh: bool,
    },
}

/// The tool window's content (`MyLoadingChangesPanel`).
pub(crate) struct ComparedChanges {
    of: Comparison,
    project: PathBuf,
    changes: Vec<Change>,
    tree: Entity<ChangesTree>,
    loading: Entity<LoadingDecorator>,
    /// Why the changes couldn't be read.
    error: Option<SharedString>,
    error_scroll: (ScrollHandle, Entity<Scrollbar>),
    reading: Option<Task<()>>,
    hiding_error: Option<Task<()>>,
}

impl EventEmitter<ComparedChangesEvent> for ComparedChanges {}

impl Focusable for ComparedChanges {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.tree.focus_handle(cx)
    }
}

impl ComparedChanges {
    fn new(of: Comparison, project: PathBuf, cx: &mut Context<Self>) -> Self {
        let options = ChangesTreeOptions {
            kind: TreeKind::Browser,
            project: project.clone(),
            icon: file_icon_for,
            inclusion: None,
            actions: &["Diff.ShowDiff", OPEN_PREVIEW, "Diff.ShowStandaloneDiff"],
            opens: true,
        };
        let tree = cx.new(|cx| ChangesTree::new(options, cx));
        cx.subscribe(&tree, |_, _, event: &ChangesTreeEvent, cx| match event {
            ChangesTreeEvent::Open => cx.emit(ComparedChangesEvent::Perform("Diff.ShowDiff".into())),
            ChangesTreeEvent::Perform(id) if id == OPEN_PREVIEW => cx.emit(ComparedChangesEvent::Perform("Diff.ShowDiff".into())),
            ChangesTreeEvent::Perform(id) => cx.emit(ComparedChangesEvent::Perform(id.clone())),
            ChangesTreeEvent::SelectionChanged { from_refresh } => {
                cx.emit(ComparedChangesEvent::SelectionChanged { from_refresh: *from_refresh });
                cx.notify();
            }
            ChangesTreeEvent::ContextMenu(position) => cx.emit(ComparedChangesEvent::ContextMenu(*position)),
            _ => {}
        })
        .detach();
        let scroll = ScrollHandle::new();
        let bar = scrollbar::for_handle(&scroll, cx);
        let loading = cx.new(|cx| LoadingDecorator::new(LoadingPlace::Middle, cx).delay(DEFAULT_DELAY));
        Self {
            of,
            project,
            changes: Vec::new(),
            tree,
            loading,
            error: None,
            error_scroll: (scroll, bar),
            reading: None,
            hiding_error: None,
        }
    }

    pub fn of(&self) -> &Comparison {
        &self.of
    }

    /// `loadChangesInBackground`.
    pub fn read(&mut self, cx: &mut Context<Self>) {
        let of = self.of.clone();
        let changes = cx.background_spawn(async move { of.read() });
        self.loading.update(cx, |loading, cx| loading.start(cx));
        self.reading = Some(cx.spawn(async move |this, cx| {
            let changes = changes.await;
            this.update(cx, |this, cx| this.show(changes, cx)).ok();
        }));
        // `startLoadingProgress`: the last error stays until it shows that it is loading.
        self.hiding_error = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEFAULT_DELAY).await;
            this.update(cx, |this, cx| {
                this.error = None;
                cx.notify();
            })
            .ok();
        }));
    }

    fn show(&mut self, changes: jolt_git::Result<Vec<Change>>, cx: &mut Context<Self>) {
        self.loading.update(cx, |loading, cx| loading.stop(cx));
        (self.reading, self.hiding_error, self.error) = (None, None, None);
        self.changes = changes.unwrap_or_else(|error| {
            log::warn!("cannot compare {} with {:?}: {error}", self.of.from, self.of.to);
            self.error = Some(error.presentable().into());
            Vec::new()
        });
        let (place, changes) = (Place::new(self.of.repository.root(), &self.project), self.changes.clone());
        self.tree.update(cx, |tree, cx| {
            tree.set_nodes_keeping_state(place, move |place, grouping| stage_tree::commit_changes(&changes, place, grouping), cx)
        });
        cx.notify();
    }

    fn requests(&self, files: &[&stage_tree::FileEntry]) -> Vec<ChangeRequest> {
        let change = |file: &&stage_tree::FileEntry| self.changes.iter().find(|change| change.path == file.path);
        files.iter().filter_map(change).map(|change| self.of.request(change)).collect()
    }

    /// The selected changes.
    pub fn selected(&self, cx: &App) -> Vec<ChangeRequest> {
        self.requests(&self.tree.read(cx).selected_files(cx))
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
        let shown = self.changes.iter().find(|change| self.of.request(change).is_same_change(request));
        if let Some(path) = shown.map(|change| change.path.clone()) {
            self.tree.update(cx, |tree, cx| tree.select_shown(|file| file.path == path, cx));
        }
    }

    pub fn can_perform(&self, id: &str, cx: &App) -> bool {
        match id {
            "Diff.ShowDiff" | CREATE_PATCH => !self.changes.is_empty(),
            GET => self.of.is_with_local() && !self.tree.read(cx).selected_files(cx).is_empty(),
            _ => true,
        }
    }

    /// `MyChangesBrowser.createPopupMenuActions`.
    pub fn menu(&self, cx: &App) -> Vec<MenuEntry> {
        let mut entries = diff_items(self.can_perform("Diff.ShowDiff", cx), cx);
        let ids = [CREATE_PATCH, GET].into_iter().filter(|id| *id != GET || self.of.is_with_local());
        entries.extend(ids.map(|id| {
            let mut item = MenuItem::new(id, ActionTexts::text(id, None, cx).unwrap_or_default());
            item.shortcut = ActionShortcuts::text(id, cx);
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
                view.update(cx, |_, cx| cx.emit(ComparedChangesEvent::Perform(id.into()))).ok();
            }
        };
        let is_with_local = self.of.is_with_local();
        let text = |key: &str| message(VCS, &format!("action.{key}.refresh.compare.with.local.panel"), &[], cx);
        let toolbar = ActionToolbar::new("compared-changes-toolbar")
            .when(is_with_local, |toolbar| {
                let help = HelpTooltip::new(text("name")).shortcut(ActionShortcuts::text(REFRESH, cx));
                toolbar.button(ActionButton::new("compared-refresh", "expui/general/refresh.svg").help(help).on_click(perform(REFRESH)))
            })
            .button(
                ActionButton::new("compared-diff", "expui/vcs/diff.svg")
                    .action("Diff.ShowDiff", None)
                    .disabled(!self.can_perform("Diff.ShowDiff", cx))
                    .on_click(perform("Diff.ShowDiff")),
            )
            .when(is_with_local, |toolbar| {
                toolbar.button(
                    ActionButton::new("compared-get", "expui/general/download.svg")
                        .action(GET, None)
                        .disabled(!self.can_perform(GET, cx))
                        .on_click(perform(GET)),
                )
            })
            .separator();
        let toolbar = browser_toolbar(toolbar, &self.tree, None, cx);
        // `hideViewerBorder` leaves a plain line, whether scrolled or not.
        let tree = under_toolbar(self.tree.clone(), true, cx.theme());
        let browser = div().relative().flex_1().min_h_0().flex().flex_col().child(toolbar).child(tree).child(self.loading.clone());
        let error = self.error.clone().map(|error| {
            let theme = cx.theme();
            let (handle, bar) = &self.error_scroll;
            let label = CopyableLabel::new("compared-error", error).color(theme.color_or("Label.errorForeground", 0xE55765));
            let content = div().id("compared-error-pane").size_full().overflow_y_scroll().track_scroll(handle).child(label);
            div().flex_none().h(px(ERROR_HEIGHT)).child(scrollbar::pane_border(
                scrollbar::vertical_pane(content, handle, bar, cx),
                window,
                cx,
            ))
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if this.of.is_with_local() && ActionKeystrokes::matches(REFRESH, &event.keystroke, cx) {
                    cx.stop_propagation();
                    cx.emit(ComparedChangesEvent::Perform(REFRESH.into()));
                }
            }))
            .children(error)
            .child(browser)
    }
}

pub(crate) enum ComparedChangesViewsEvent {
    Show,
    Hide,
    View(Entity<ComparedChanges>, ComparedChangesEvent),
}

/// The Changes tool window (`ChangesBrowserToolWindow`), which has one content at a time.
pub(crate) struct ComparedChangesViews {
    project: PathBuf,
    contents: Contents<ComparedChanges>,
}

impl EventEmitter<ComparedChangesViewsEvent> for ComparedChangesViews {}

impl ComparedChangesViews {
    pub fn new(project: &Path, cx: &mut App) -> Self {
        Self { project: project.to_path_buf(), contents: Contents::new(cx) }
    }

    /// `ChangesBrowserToolWindow.showTab`.
    pub fn show(&mut self, of: Comparison, cx: &mut Context<Self>) {
        let title = of.title(cx);
        let view = cx.new(|cx| ComparedChanges::new(of, self.project.clone(), cx));
        let events = cx.subscribe(&view, |_, view, event: &ComparedChangesEvent, cx| {
            cx.emit(ComparedChangesViewsEvent::View(view, event.clone()));
        });
        self.contents.tabs.clear();
        self.contents.push(Content { view, title, pinned: false, _events: events });
        cx.emit(ComparedChangesViewsEvent::Show);
        cx.notify();
    }

    pub fn shown(&self) -> Option<&Entity<ComparedChanges>> {
        self.contents.selected().map(|tab| &tab.view)
    }

    pub fn select_shown(&mut self, request: &ChangeRequest, cx: &mut Context<Self>) {
        if let Some(view) = self.shown().cloned() {
            view.update(cx, |view, cx| view.select_shown(request, cx));
        }
    }
}

impl ContentManager for ComparedChangesViews {
    type View = ComparedChanges;

    fn contents(&self) -> &Contents<ComparedChanges> {
        &self.contents
    }

    fn contents_mut(&mut self) -> &mut Contents<ComparedChanges> {
        &mut self.contents
    }

    fn emptied(&mut self, cx: &mut Context<Self>) {
        cx.emit(ComparedChangesViewsEvent::Hide);
    }

    fn simplifies_only_tab(&self) -> bool {
        true
    }
}

impl Render for ComparedChangesViews {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().children(self.contents.selected().map(|tab| tab.view.clone()))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::TestAppContext;
    use jolt_git::FileStatus;

    use super::*;
    use crate::change_diff::Revision;
    use crate::test_support::{commit, git, load_texts, repository};

    type Performed = Rc<RefCell<Vec<ComparedChangesEvent>>>;

    fn shown(views: &Entity<ComparedChangesViews>, cx: &TestAppContext) -> Entity<ComparedChanges> {
        cx.read(|cx| views.read(cx).shown().unwrap().clone())
    }

    fn read(views: &Entity<ComparedChangesViews>, cx: &mut TestAppContext) -> Vec<String> {
        let view = shown(views, cx);
        view.update(cx, |view, cx| view.read(cx));
        cx.run_until_parked();
        cx.read(|cx| view.read(cx).tree.read(cx).all_files().iter().map(|file| file.path.display().to_string()).collect())
    }

    #[gpui::test]
    fn compares_commits_and_the_files_on_the_disk(cx: &mut TestAppContext) {
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            load_texts(cx);
        });
        let (folder, repository) = repository(&[("a", "one\n"), ("in/b", "b\n"), ("old", "1\n2\n3\n4\n5\n6\n")]);
        let root = repository.root().to_path_buf();
        jolt_settings::ProjectProperties::keep_in_memory(&root);
        let first = git(folder.path(), &["rev-parse", "HEAD"]).trim().to_owned();
        commit(folder.path(), &[("a", "two\n"), ("in/c", "c\n")], "second");
        let second = git(folder.path(), &["rev-parse", "HEAD"]).trim().to_owned();
        let views = cx.new(|cx| ComparedChangesViews::new(&root, cx));
        let events = Performed::default();
        let heard = events.clone();
        let _events = cx.update(|cx| {
            cx.subscribe(&views, move |_, event, _| {
                if let ComparedChangesViewsEvent::View(_, event) = event {
                    heard.borrow_mut().push(event.clone());
                }
            })
        });
        let compare = |from: &str, to: Option<&str>, paths: Option<&[&str]>, cx: &mut TestAppContext| {
            let paths = paths.map(|paths| paths.iter().map(|path| (*path).to_owned()).collect());
            let of = Comparison { repository: repository.clone(), from: from.to_owned(), to: to.map(str::to_owned), paths };
            views.update(cx, |views, cx| views.show(of, cx));
            let files = read(&views, cx);
            (cx.read(|cx| views.read(cx).contents.tabs[0].title.to_string()), files)
        };
        let (first_hash, second_hash) = (short_hash(&first).to_owned(), short_hash(&second).to_owned());

        let (title, files) = compare(&first, Some(&second), None, cx);
        assert_eq!(title, format!("Changes Between {first_hash} and {second_hash}"));
        assert_eq!(files, ["in/c", "a"]);
        cx.read(|cx| {
            let view = views.read(cx).shown().unwrap().read(cx);
            assert!(!view.can_perform(GET, cx) && view.can_perform("Diff.ShowDiff", cx));
            assert!(!view.menu(cx).iter().any(|entry| matches!(entry, MenuEntry::Item(item) if item.id == GET)));
            let request = &view.chain(cx).0[1];
            assert_eq!(request.before, Some((Revision::Commit(first.clone()), root.join("a"))));
            assert_eq!(request.after, Some((Revision::Commit(second.clone()), root.join("a"))));
        });

        // Only some paths, and with the files on the disk, of which git doesn't know the new ones.
        std::fs::rename(root.join("old"), root.join("in/new")).unwrap();
        std::fs::write(root.join("unknown"), "x\n").unwrap();
        git(folder.path(), &["add", "-A", "old", "in/new"]);
        let (title, files) = compare(&second, None, Some(&["in", "a"]), cx);
        assert_eq!(title, format!("Changes Between {second_hash} and local version in in, a"));
        assert_eq!(files, ["in/new"]);
        let (_, files) = compare(&second, None, None, cx);
        assert_eq!(files, ["in/new"]);
        let view = shown(&views, cx);
        cx.read(|cx| {
            let change = &view.read(cx).changes[0];
            assert_eq!((change.status, change.old_path.as_deref()), (FileStatus::Modified, Some(Path::new("old"))));
            let request = &view.read(cx).chain(cx).0[0];
            assert_eq!(request.before, Some((Revision::Commit(second.clone()), root.join("old"))));
            assert_eq!(request.after, Some((Revision::Local, root.join("in/new"))));
            assert!(!view.read(cx).can_perform(GET, cx), "nothing is selected");
        });

        // Reading them again keeps the selection.
        view.update(cx, |view, cx| view.tree.update(cx, |tree, cx| tree.select_files(&["in/new"], cx)));
        cx.run_until_parked();
        assert!(matches!(events.borrow_mut().pop(), Some(ComparedChangesEvent::SelectionChanged { from_refresh: false })));
        std::fs::write(root.join("a"), "three\n").unwrap();
        assert_eq!(read(&views, cx), ["in/new", "a"]);
        cx.read(|cx| {
            let view = view.read(cx);
            assert!(view.can_perform(GET, cx));
            assert_eq!(view.selected(cx).len(), 1);
            assert_eq!(view.chain(cx).1, 0);
            assert_eq!(view.selected_or_all(cx).len(), 1);
        });

        // What can't be read is told, over an empty list.
        let (_, files) = compare("0123456789012345678901234567890123456789", None, None, cx);
        assert!(files.is_empty());
        assert!(cx.read(|cx| views.read(cx).shown().unwrap().read(cx).error.clone()).is_some());
    }
}
