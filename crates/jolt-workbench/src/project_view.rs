// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ide/util/treeView/NodeRenderer.java (the node's text and location)
// - platform/editor-ui-api/src/com/intellij/ide/projectView/PresentationData.kt (the location prefix)
// - platform/platform-impl/src/com/intellij/openapi/fileTypes/impl/FileTypeManagerImpl.java (ignored names)
// - platform/lang-impl/src/com/intellij/ide/projectView/impl/AbstractProjectViewPane.java
// - platform/lang-impl/src/com/intellij/ide/projectView/actions/SelectFileAction.kt
// - platform/lang-impl/src/com/intellij/ide/projectView/actions/ExpandRecursivelyAction.kt
// - platform/platform-api/src/com/intellij/util/ui/tree/TreeUtil.java
// - platform/platform-api/src/com/intellij/ui/AutoScrollToSourceHandler.kt
// - platform/lang-impl/src/com/intellij/ide/projectView/impl/ProjectViewImpl.java
// - platform/lang-impl/src/com/intellij/ide/projectView/impl/ProjectViewPane.java (its font)
// - platform/lang-impl/src/com/intellij/ide/projectView/impl/AbstractProjectViewPaneWithAsyncSupport.java (marks in the scroll bar)
// - platform/lang-api/src/com/intellij/ide/projectView/ProjectViewNode.java (files with errors)
// - platform/editor-ui-api/src/com/intellij/ide/util/treeView/AbstractTreeNode.java

//! The Project tool window: a tree of the project's files.

mod nesting_dialog;

mod dragging;
mod options;
mod presentation;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};
use presentation::Presentation;
pub(crate) use presentation::file_size;

pub(crate) fn scratch_dir() -> Option<MachinePathBuf> {
    jolt_settings::scratch_folder().map(Into::into)
}
/// The file color of the scope Non-Project Files, which excluded files are in
/// (`NonProjectFilesScope.getDefaultColorName`, `FileColorManagerImpl.ourDefaultColors`).
pub(crate) fn non_project_color(cx: &App) -> gpui::Hsla {
    let theme = cx.theme();
    theme.color_or("FileColor.Yellow", if theme.is_dark() { 0x4F4B41 } else { 0xFFFFE4 })
}

mod scope;
use scope::Model;
pub(crate) use scope::{Pane, Sort};
use std::collections::{HashMap, HashSet};

use crate::file_statuses::FileStatuses;
pub use crate::file_type::{file_icon, file_icon_for};
use crate::opened_files;
use crate::project_files::{Entry, Folders, ProjectFiles};
use crate::workers;
use gpui::{App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Render, Window};
use jolt_protocol::DescribeFile;
use jolt_protocol::{FolderAmount, ReadSourceFolders};
use jolt_ui::ActiveTheme;
use jolt_ui::advanced_settings::{self, SHOW_SCRATCHES};
use jolt_ui::colored_text::{CellFont, ColoredCell, Fragment};
use jolt_ui::current_theme::{tree as tree_theme, window};
use jolt_ui::error_stripe::ErrorStripe;
use jolt_ui::icons::{file_types, nodes};
use jolt_ui::tree::{Tree, TreeEvent, TreeLayout, TreeNode};

/// Emitted when the user opens a file from the tree.
pub struct OpenFile(pub MachinePathBuf);

pub struct SelectFile {
    pub path: MachinePathBuf,
    pub preview: bool,
}
impl EventEmitter<SelectFile> for ProjectView {}

/// Emitted for a right click: the node it selected, if any, and where (`PopupHandler`).
pub struct ShowContextMenu {
    pub path: Option<MachinePathBuf>,
    pub position: gpui::Point<gpui::Pixels>,
}

pub struct ProjectView {
    root: MachinePathBuf,
    model: Model,
    files: Entity<ProjectFiles>,
    /// Those that the rows were made from.
    revision: usize,
    rows: std::rc::Rc<std::cell::RefCell<Presentation>>,
    /// The files with errors.
    problem_files: HashSet<MachinePathBuf>,
    states: HashMap<Pane, (HashSet<MachinePathBuf>, Option<MachinePathBuf>)>,
    follow: bool,
    single_files: bool,
    single_dirs: bool,
    last_active: Option<MachinePathBuf>,
    /// Whether the option for the scratches is on; the setting that allows them may be off.
    shows_scratches: bool,
    tree: Entity<Tree<MachinePathBuf>>,
    navigation: Option<gpui::Task<()>>,
    expansion: Option<gpui::Task<()>>,
    /// Selects a file whose folders are being read.
    selecting: Option<gpui::Task<()>>,
    /// Looks for the files opened alone.
    look: Option<gpui::Task<()>>,
}

impl EventEmitter<jolt_ui::tree::TreeDrop<MachinePathBuf>> for ProjectView {}
impl EventEmitter<jolt_ui::tree::FilesDrop<MachinePathBuf>> for ProjectView {}
impl EventEmitter<OpenFile> for ProjectView {}
impl EventEmitter<ShowContextMenu> for ProjectView {}

impl Focusable for ProjectView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.tree.focus_handle(cx)
    }
}

impl ProjectView {
    pub fn new(root: MachinePathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let location = location(&root);
        let bigger_font = jolt_ui::advanced_settings::BIGGER_FONT_IN_PROJECT_VIEW.is_on();
        let rows = std::rc::Rc::new(std::cell::RefCell::new(Presentation { bigger_font, ..Presentation::default() }));
        let renderer = {
            let rows = rows.clone();
            let (root, location) = (root.clone(), location.clone());
            move |row: &jolt_ui::tree::TreeRow<MachinePathBuf>, state: jolt_ui::tree::CellState, _: &mut Window, cx: &mut App| {
                // `ColoredTreeCellRenderer`: the speed search's matches marked in the name, the main
                // text (the location and details are appended as other text).
                let cell = project_cell(row, &root, &location, state.row_height, &rows.borrow(), cx);
                jolt_ui::tree::paint_element(jolt_ui::speed_search::highlight(cell, 1, state.speed_search.as_deref()))
            }
        };
        let layout = TreeLayout::from_theme(cx);
        let tree = cx.new(|cx| {
            let mut tree = Tree::new(layout, renderer, cx).restores_selection();
            // `ProjectViewPane`'s tree selects several nodes (`DISCONTIGUOUS_TREE_SELECTION`).
            tree.set_multiple_selection(true);
            let names = rows.clone();
            tree.set_search_text(move |p| names.borrow().name(p));
            let nesting = rows.clone();
            tree.set_actionable_branches(move |p| nesting.borrow().files_with_children.contains(p));
            let excluded = rows.clone();
            tree.set_row_background(move |path, cx| {
                let rows = excluded.borrow();
                rows.folders.is_excluded(path).then(|| non_project_color(cx))
            });
            {
                let (rows, root, location) = (rows.clone(), root.clone(), location.clone());
                let cell = move |row: &_, height, cx: &App| project_cell(row, &root, &location, height, &rows.borrow(), cx);
                tree.set_dragging(dragging::dragging(cell));
            }
            let marked = rows.clone();
            // `getStripe`: an open folder leaves its mark to the files in it.
            tree.set_error_stripes(
                move |path, expanded, cx| {
                    let rows = marked.borrow();
                    let is_open_folder = expanded && !rows.files_with_children.contains(path);
                    let color = (!is_open_folder && rows.with_problems.contains(path)).then(|| problem_attributes(cx)?.error_stripe);
                    Some(ErrorStripe::new(color??, 1))
                },
                cx,
            );
            let rows = rows.clone();
            let root = root.clone();
            tree.set_cell_width(move |row, window, cx| {
                project_cell(row, &root, &location, 0., &rows.borrow(), cx).preferred_width(window, cx)
            });
            tree
        });
        jolt_ui::tree::auto_scroll_to_source(
            &tree,
            |this: &Self, cx| this.single_files || Self::preview_enabled(cx),
            |this, path, cx| this.scroll_to_source(path.clone(), cx),
            window,
            cx,
        );
        cx.subscribe(&tree, |_, _, event: &jolt_ui::tree::TreeDrop<MachinePathBuf>, cx| cx.emit(event.clone())).detach();
        cx.subscribe(&tree, |_, _, event: &jolt_ui::tree::FilesDrop<MachinePathBuf>, cx| cx.emit(event.clone())).detach();
        cx.subscribe(&tree, |this, tree, event: &TreeEvent<MachinePathBuf>, cx| match event {
            // Folders load their children when they expand.
            TreeEvent::ExpansionChanged(_) => this.rebuild(cx),
            // A folder without children is a leaf like a file, but doesn't open.
            TreeEvent::Activated(path) if this.rows.borrow().empty_folders.contains(path) => {}
            TreeEvent::Activated(path) => this.open(path, true, cx),
            // Below the rows it is for what is selected.
            TreeEvent::ContextMenu { id, position } => {
                let id = id.as_ref().or(tree.read(cx).selected()).cloned();
                if !id.as_ref().is_some_and(|p| p.as_os_str().is_empty()) {
                    cx.emit(ShowContextMenu { path: id, position: *position })
                }
            }
            TreeEvent::SelectionChanged(_) => {
                this.selecting = None;
                cx.notify()
            }
            TreeEvent::Opened(_) | TreeEvent::Entered(_) | TreeEvent::Edited { .. } => {}
        })
        .detach();
        crate::edit_source::on_enter(&tree, |this: &Self, path, _| this.is_file(path), Self::open, cx);
        // Files take their status's color as version control refreshes (`FileStatusListener`).
        cx.observe_global::<FileStatuses>(|this, cx| {
            if this.pane() == Pane::Changed {
                this.changed_paths(cx);
                this.rebuild(cx)
            } else {
                this.tree.update(cx, |_, cx| cx.notify())
            }
        })
        .detach();
        cx.observe_global::<crate::problem_files::ProblemFiles>(Self::update_problem_files).detach();
        cx.observe_global::<jolt_settings::TreePresentation>(|this, cx| {
            this.update_presentation(cx);
            this.rebuild(cx);
            cx.notify();
        })
        .detach();
        // `ScratchTreeStructureProvider`'s listener.
        cx.observe_global::<advanced_settings::Changed>(|this, cx| {
            if this.model.hide_scratches != this.hides_scratches() {
                this.update_presentation(cx);
                this.rebuild(cx);
            }
        })
        .detach();
        let files = ProjectFiles::of(&root, cx);
        cx.observe(&files, |this, files, cx| {
            // Expanding goes on with what is new.
            if this.expansion.is_none() && this.revision != files.read(cx).revision() {
                this.rebuild(cx);
            }
        })
        .detach();
        let view = Self {
            rows,
            files,
            revision: 0,
            selecting: None,
            problem_files: HashSet::new(),
            root: root.clone(),
            tree,
            navigation: None,
            expansion: None,
            look: None,
            model: Model::default(),
            states: HashMap::new(),
            follow: false,
            single_files: false,
            single_dirs: false,
            last_active: None,
            shows_scratches: true,
        };
        view.tree.update(cx, |tree, cx| {
            tree.expand_all_of([root.clone()], cx);
            tree.select(Some(root.clone()), cx);
        });
        let mut view = view;
        view.update_presentation(cx);
        if view.is_of_scratches() {
            view.model.opened = opened_files::listed();
            view.tree.update(cx, |tree, cx| tree.expand_all_of([MachinePathBuf::new()], cx));
            view.look_for_opened(cx);
        }
        view.rebuild(cx);
        view.read_sources(cx);
        view
    }

    fn open(&mut self, path: &MachinePathBuf, focus: bool, cx: &mut Context<Self>) {
        self.navigation = None;
        if focus {
            cx.emit(OpenFile(path.clone()));
        } else {
            cx.emit(SelectFile { path: path.clone(), preview: false });
        }
    }

    /// Whether a row is of a file.
    fn is_file(&self, path: &MachinePath) -> bool {
        !path.as_os_str().is_empty() && self.model.folders.is_folder(path) != Some(true)
    }

    /// The folders with sources, for the scopes (`ProjectProductionScope`, `TestsScope`).
    fn read_sources(&mut self, cx: &mut Context<Self>) {
        let sources = crate::workers::ask(&self.root, |project| ReadSourceFolders { project }, cx);
        crate::workers::detach(crate::workers::then(sources, self, cx, |this, sources, cx| {
            let machine = this.root.machine();
            let sources = sources.unwrap_or_default().into_iter().map(|source| (machine.path(&source.folder), source.is_test));
            let sources = sources.collect();
            if this.model.sources != sources {
                this.model.sources = sources;
                this.rebuild(cx);
            }
        }));
    }

    /// `EditSourceAction`: opens the selected files.
    pub(crate) fn edit_source(&mut self, cx: &mut Context<Self>) {
        for path in crate::edit_source::selected_sources(self.tree.read(cx), |path| self.is_file(path)) {
            self.open(&path, true, cx);
        }
    }

    /// How the view orders files, by its options.
    pub(crate) fn order(&self) -> (Sort, bool) {
        (self.model.sort, self.model.mix_folders)
    }

    /// Puts files and folders in the view's order.
    pub(crate) fn sort_files(&self, entries: &mut Vec<&Entry>) {
        self.model.sort(entries);
    }

    /// Whether the scratch files have no node beside the project's. They are what it shows in their own window.
    fn hides_scratches(&self) -> bool {
        !(self.shows_scratches && SHOW_SCRATCHES.is_on()) || self.is_of_scratches()
    }

    /// Whether it is that of the scratch files' own window.
    fn is_of_scratches(&self) -> bool {
        crate::scratches::is_place(&self.root)
    }

    /// Lists those of the files opened alone that are there. On a network drive that can take a while to tell.
    fn look_for_opened(&mut self, cx: &mut Context<Self>) {
        let listed = opened_files::listed();
        let look = crate::editor_area::Kinds::read(&self.root, listed.clone(), cx);
        self.look = Some(cx.spawn(async move |this, cx| {
            let kinds = look.await;
            let gone: Vec<_> = listed.into_iter().filter(|file| !kinds.is_file(file)).collect();
            this.update(cx, |this, cx| {
                let mut files = opened_files::listed();
                files.retain(|file| !gone.contains(file));
                this.show_opened(files, cx);
            })
            .ok();
        }));
    }

    fn show_opened(&mut self, files: Vec<MachinePathBuf>, cx: &mut Context<Self>) {
        if self.model.opened != files {
            self.model.opened = files;
            self.rebuild(cx);
        }
    }

    /// Adds those of the files in the editors that aren't scratch files to the list of files opened alone.
    fn add_opened(&mut self, mut files: Vec<MachinePathBuf>, cx: &mut Context<Self>) {
        files.retain(|file| !file.starts_with(&self.root) && !self.model.opened.contains(file));
        if files.is_empty() {
            return;
        }
        opened_files::add(files.iter().cloned());
        let mut shown = opened_files::listed();
        shown.retain(|file| files.contains(file) || self.model.opened.contains(file));
        self.tree.update(cx, |tree, cx| tree.expand_all_of([MachinePathBuf::new()], cx));
        self.show_opened(shown, cx);
    }

    /// Those of `files` that are in the list of files opened alone.
    pub(crate) fn opened_among(&self, files: &[MachinePathBuf]) -> Vec<MachinePathBuf> {
        files.iter().filter(|file| self.model.opened.contains(file)).cloned().collect()
    }

    /// Takes files off that list.
    pub(crate) fn remove_opened(&mut self, files: &[MachinePathBuf], cx: &mut Context<Self>) {
        opened_files::remove(files);
        let mut left = self.model.opened.clone();
        left.retain(|file| !files.contains(file));
        self.show_opened(left, cx);
    }

    fn update_presentation(&mut self, cx: &App) {
        let options = jolt_settings::ProjectProperties::get(&self.root, "projectView").unwrap_or_default();
        self.model.compact = options["compactDirectories"].as_bool().unwrap_or(false);
        self.model.disable_nesting = !options["useFileNestingRules"].as_bool().unwrap_or(true);
        self.shows_scratches = options["showScratchesAndConsoles"].as_bool().unwrap_or(true);
        self.model.hide_scratches = self.hides_scratches();
        if let Some(settings) = cx.try_global::<jolt_settings::TreePresentation>() {
            self.model.details = settings.file_details;
            self.model.rules = presentation::closure(&settings.rules);
        }
    }

    fn save_presentation(&self) {
        jolt_settings::ProjectProperties::set(
            &self.root,
            "projectView",
            serde_json::json!({
                "compactDirectories":self.model.compact,"useFileNestingRules":!self.model.disable_nesting,"showScratchesAndConsoles":self.shows_scratches
            }),
        );
    }

    fn preview_enabled(cx: &App) -> bool {
        cx.try_global::<jolt_settings::PreviewTabs>().is_some_and(|v| v.0)
    }

    fn scroll_to_source(&mut self, path: MachinePathBuf, cx: &mut Context<Self>) {
        let preview = Self::preview_enabled(cx);
        if !preview && !self.single_files {
            return;
        }
        let described = workers::ask(&self.root, |_| DescribeFile { path: workers::folder(&path) }, cx);
        workers::detach(workers::then(described, self, cx, move |this, file, cx| {
            let is_small = file.flatten().is_some_and(|file| file.size <= jolt_editor::document::INTELLISENSE_LIMIT);
            // Another one may have been selected since.
            if is_small && this.selected(cx) == Some(&path) && file_icon_for(&path) != file_types::UNKNOWN {
                cx.emit(SelectFile { path, preview });
            }
        }));
    }

    /// Whether the tree is scrolled away from its top.
    pub fn is_scrolled(&self, cx: &App) -> bool {
        self.tree.read(cx).is_scrolled()
    }

    /// Where a popup for the selection shows, in window coordinates.
    pub fn popup_location(&self, cx: &App) -> Option<gpui::Point<gpui::Pixels>> {
        self.tree.read(cx).popup_location()
    }

    pub fn selected<'a>(&self, cx: &'a App) -> Option<&'a MachinePath> {
        self.tree.read(cx).selected().filter(|p| !p.as_os_str().is_empty()).map(MachinePathBuf::as_path)
    }

    /// Every selected file and folder, in the order they were selected (`getSelectedPaths`).
    pub fn selection(&self, cx: &App) -> Vec<MachinePathBuf> {
        self.tree.read(cx).selection_order().into_iter().filter(|p| !p.as_os_str().is_empty()).collect()
    }

    pub fn pane(&self) -> Pane {
        self.model.pane
    }
    pub fn is_empty(&self, cx: &App) -> bool {
        self.tree.read(cx).rows().is_empty()
    }
    pub fn sort(&self) -> Sort {
        self.model.sort
    }
    pub fn folders_first(&self) -> bool {
        !self.model.mix_folders
    }
    pub fn show_excluded(&self) -> bool {
        !self.model.hide_excluded
    }
    fn changed_paths(&mut self, cx: &App) {
        self.model.set_paths(&self.root, FileStatuses::changed(cx).map(MachinePath::to_owned));
    }

    fn tree_root(&self) -> MachinePathBuf {
        if self.pane() == Pane::Scratches
            && let Some(config) = jolt_settings::config_dir()
        {
            return config.join("scratches").into();
        }
        self.root.clone()
    }
    /// Whether it always selects the opened file (`isAutoscrollFromSource`).
    pub fn follows_editor(&self) -> bool {
        self.follow
    }

    /// Has the folders read that a file is in, so that the panes that can show it are known.
    pub fn look_up(&self, path: &MachinePath, cx: &mut App) {
        let inside = path.ancestors().skip(1).take_while(|folder| folder.starts_with(&self.root)).map(MachinePath::to_owned);
        self.files.update(cx, |files, cx| files.load(inside.collect::<Vec<_>>(), cx));
    }

    /// The panes that can show `path` (`ProjectViewSelectInTarget.canSelect`, `ScopePaneSelectInTarget.isSubIdSelectable`); the
    /// scopes are for files. `tabs` are the open files.
    pub fn panes_with(&self, path: &MachinePath, tabs: Vec<MachinePathBuf>, cx: &App) -> Vec<Pane> {
        let folders = self.files.read(cx).folders().clone();
        let is_dir = folders.is_folder(path).unwrap_or_default();
        let is_scratch = scratch_dir().is_some_and(|folder| path.starts_with(folder));
        let mut model = self.model.clone();
        let mut accepts = |pane| match pane {
            Pane::Project if self.model.opened.iter().any(|file| file == path) => true,
            Pane::Project if is_scratch => !model.hide_scratches,
            Pane::Scratches => is_scratch && !is_dir,
            Pane::Open => tabs.iter().any(|tab| self.root.join(tab) == path),
            Pane::Changed => FileStatuses::is_changed(path, cx),
            _ if !path.starts_with(&self.root) => false,
            Pane::Files | Pane::Production | Pane::Tests if is_dir => false,
            _ => {
                model.pane = pane;
                !folders.is_gone(path) && model.accepts(path, is_dir, folders.is_excluded(path))
            }
        };
        Pane::ALL.into_iter().filter(|pane| accepts(*pane)).collect()
    }

    pub fn switch(&mut self, pane: Pane, tabs: Vec<MachinePathBuf>, cx: &mut Context<Self>) {
        if self.pane() == pane {
            return;
        }
        let tree = self.tree.read(cx);
        self.states.insert(self.pane(), (tree.expanded().clone(), tree.selected().cloned()));
        self.model.pane = pane;
        self.model.set_paths(&self.root, []);
        if pane == Pane::Open {
            self.model.set_paths(&self.root, tabs)
        }
        if pane == Pane::Changed {
            self.changed_paths(cx)
        }
        let root = self.tree_root();
        let (expanded, selection) = self.states.remove(&pane).unwrap_or_else(|| {
            let mut expanded = HashSet::from([root.clone()]);
            if matches!(pane, Pane::Open | Pane::Changed) {
                expanded.extend(self.model.folders_of_paths.iter().cloned())
            }
            (expanded, Some(root))
        });
        self.tree.update(cx, |tree, cx| tree.set_expanded_set(expanded, cx));
        self.rebuild(cx);
        self.tree.update(cx, |tree, cx| {
            let selection =
                selection.filter(|p| tree.rows().iter().any(|r| r.id == *p)).or_else(|| tree.rows().first().map(|r| r.id.clone()));
            tree.select(selection, cx);
        });
        cx.notify();
    }
    pub fn editors_changed(&mut self, editors: &Entity<crate::editor_area::EditorArea>, cx: &mut Context<Self>) {
        if self.is_of_scratches() {
            let files = editors.read(cx).files().collect();
            self.add_opened(files, cx);
        }
        if self.pane() == Pane::Open {
            let old = std::mem::take(&mut self.model.paths);
            self.model.set_paths(&self.root, editors.read(cx).tab_paths());
            if old != self.model.paths {
                let added = self.model.folders_of_paths.difference(&old).cloned();
                self.tree.update(cx, |tree, cx| tree.expand_all_of(added, cx));
                self.rebuild(cx)
            }
        }
        let active = editors.read(cx).active_path().map(|p| self.root.join(p));
        if active != self.last_active {
            if active.as_ref().is_some_and(|p| scratch_dir().is_some_and(|root| p.starts_with(root))) {
                self.rebuild(cx);
            }
            self.last_active = active.clone();
            if self.follow
                && let Some(path) = active
            {
                self.select(&path, cx)
            }
        }
    }

    pub fn collapse(&mut self, cx: &mut Context<Self>) {
        self.expansion = None;
        self.tree.update(cx, |tree, cx| tree.collapse_to_top(cx));
        self.rebuild(cx);
    }

    /// `DefaultTreeExpander.canExpandSelected`: whether anything is selected, Scratches and Consoles too.
    pub fn can_expand_selected(&self, cx: &App) -> bool {
        self.tree.read(cx).selected().is_some()
    }

    /// DefaultTreeExpander.expandSelected and TreeUtil.promiseExpandRecursively
    /// visit the selected subtree on a background thread. Keep sibling state.
    pub fn expand_selected(&mut self, cx: &mut Context<Self>) {
        // ScratchTreeStructureProvider excludes the synthetic root from a
        // project expansion, but it can itself be the explicit anchor.
        let Some(mut anchor) = self.tree.read(cx).selected().cloned() else { return };
        if anchor.as_os_str().is_empty() {
            let Some(dir) = scratch_dir() else { return };
            self.tree.update(cx, |tree, cx| tree.expand_all_of([MachinePathBuf::new()], cx));
            if self.is_of_scratches() {
                return self.rebuild(cx);
            }
            anchor = dir;
        }
        if self.model.folders.is_folder(&anchor) == Some(false) && !self.rows.borrow().files_with_children.contains(&anchor) {
            return;
        }
        let mut expanded = self.tree.read(cx).expanded().clone();
        let root = self.tree_root();
        // `TreeUtil.promiseExpandRecursively` expands as it visits, so the tree grows level by level
        // rather than all at once at the end of a long walk.
        self.expansion = Some(cx.spawn(async move |this, cx| {
            let mut depth = 1;
            loop {
                let model = this.update(cx, |this, cx| {
                    this.take_folders(cx);
                    this.model.clone()
                });
                let Ok(model) = model else { return };
                let (root, anchor, mut next) = (root.clone(), anchor.clone(), expanded.clone());
                let (next, roots, mut rows) = cx
                    .background_spawn(async move {
                        let mut rows = Presentation::default();
                        let roots = rows.build(root, &mut next, Some((&anchor, depth)), &model);
                        (next, roots, rows)
                    })
                    .await;
                if !rows.missing.is_empty() {
                    let missing = rows.missing.drain().collect();
                    let Ok(told) = this.update(cx, |this, cx| this.files.update(cx, |files, cx| files.known(missing, cx))) else { return };
                    if let Err(later) = told {
                        later.await;
                    }
                    continue;
                }
                // Done once the walk listed no folder at this depth.
                let done = rows.deepest < depth;
                expanded = next.clone();
                let applied = this.update(cx, |this, cx| {
                    this.present(rows);
                    this.tree.update(cx, |tree, cx| {
                        tree.set_expanded_set(next, cx);
                        tree.set_roots(roots, cx);
                    });
                    if done {
                        this.expansion = None;
                        if this.revision != this.files.read(cx).revision() {
                            this.rebuild(cx);
                        }
                    }
                });
                if applied.is_err() || done {
                    break;
                }
                depth += 1;
            }
        }));
    }

    /// Takes over what is known of the folders.
    fn take_folders(&mut self, cx: &App) {
        let files = self.files.read(cx);
        (self.model.folders, self.revision) = (files.folders().clone(), files.revision());
    }

    /// Reads the folders again and selects `path`, its folders expanded (`ProjectView.selectPsiElement`).
    pub fn select(&mut self, path: &MachinePath, cx: &mut Context<Self>) {
        let mut root = self.tree_root();
        let is_opened = self.pane() == Pane::Project && self.model.opened.iter().any(|file| file == path);
        if is_opened {
            self.tree.update(cx, |tree, cx| tree.expand_all_of([MachinePathBuf::new()], cx));
        } else if self.pane() == Pane::Project
            && !self.model.hide_scratches
            && let Some(s) = scratch_dir()
            && path.starts_with(&s)
        {
            root = s;
            self.tree.update(cx, |tree, cx| tree.expand_all_of([MachinePathBuf::new()], cx));
        }
        if !is_opened && !path.starts_with(&root) {
            return;
        }
        let folders: Vec<MachinePathBuf> = match is_opened {
            true => Vec::new(),
            false => path.ancestors().skip(1).take_while(|folder| folder.starts_with(&root)).map(MachinePath::to_path_buf).collect(),
        };
        let (path, inside) = (path.to_owned(), folders.clone());
        match self.files.update(cx, |files, cx| files.known(folders, cx)) {
            Ok(()) => self.select_known(&path, inside, is_opened, cx),
            Err(later) => {
                self.selecting = Some(cx.spawn(async move |this, cx| {
                    later.await;
                    this.update(cx, |this, cx| this.select_known(&path, inside, is_opened, cx)).ok();
                }));
            }
        }
    }

    fn select_known(&mut self, path: &MachinePath, folders: Vec<MachinePathBuf>, is_opened: bool, cx: &mut Context<Self>) {
        self.take_folders(cx);
        let known = &self.model.folders;
        let is_shown = || !known.is_gone(path) && self.model.accepts(path, known.is_folder(path) == Some(true), known.is_excluded(path));
        if !is_opened && !is_shown() {
            return;
        }
        self.tree.update(cx, |tree, cx| tree.expand_all_of(folders, cx));
        self.rebuild(cx);
        self.tree.update(cx, |tree, cx| {
            let rows = self.rows.borrow();
            if let Some(parent) = rows.parents.get(path) {
                tree.expand_all_of([parent.clone()], cx);
            }
            tree.select(Some(rows.compacted.get(path).cloned().unwrap_or_else(|| path.to_owned())), cx);
            tree.reveal_selection(false)
        });
    }

    /// Reads the folders again (`ProjectView.refresh`).
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.is_of_scratches() {
            self.look_for_opened(cx);
        }
        self.read_again(cx);
        self.read_sources(cx);
    }

    fn read_again(&mut self, cx: &mut Context<Self>) {
        self.files.update(cx, |files, cx| files.refresh(cx));
        self.rebuild(cx);
    }

    /// Reads the folders again after files have been given other names or places. One that keeps its folder is the same node.
    pub(crate) fn relocated(&mut self, moves: &[(MachinePathBuf, MachinePathBuf)], cx: &mut Context<Self>) {
        let renamed: Vec<_> = moves.iter().filter(|(old, new)| old.parent() == new.parent()).cloned().collect();
        self.tree.update(cx, |tree, _| {
            tree.rename_ids(|id| {
                let (new, rest) = renamed.iter().find_map(|(old, new)| Some((new, id.strip_prefix(old).ok()?)))?;
                Some(if rest.as_os_str().is_empty() { new.clone() } else { new.join(rest) })
            });
        });
        if self.is_of_scratches() {
            opened_files::relocated(moves);
            self.model.opened = opened_files::listed();
        }
        self.read_again(cx);
    }

    /// Shows other rows, of which those cut stay so.
    fn present(&self, mut rows: Presentation) {
        let mut shown = self.rows.borrow_mut();
        rows.cut = std::mem::take(&mut shown.cut);
        rows.bigger_font = shown.bigger_font;
        self.mark_problems(&mut rows);
        *shown = rows;
    }

    fn mark_problems(&self, rows: &mut Presentation) {
        rows.mark_problems(
            self.problem_files.iter().filter(|file| self.model.accepts(file, false, self.model.folders.is_excluded(file))),
            &self.root,
        );
    }

    /// Underlines the files with errors and the folders they are in (`ProblemListener`).
    fn update_problem_files(&mut self, cx: &mut Context<Self>) {
        let files = crate::problem_files::ProblemFiles::of(&self.root, cx);
        if files.is_some_and(|files| self.problem_files != *files) {
            self.problem_files = files.cloned().unwrap_or_default();
            self.mark_problems(&mut self.rows.borrow_mut());
            self.tree.update(cx, |tree, cx| tree.error_stripes_changed(cx));
        }
    }

    /// Greys the rows of what is cut to the clipboard.
    pub(crate) fn set_cut(&mut self, paths: Vec<MachinePathBuf>, cx: &mut Context<Self>) {
        let cut: HashSet<_> = paths.into_iter().collect();
        if self.rows.borrow().cut != cut {
            self.rows.borrow_mut().cut = cut;
            self.tree.update(cx, |_, cx| cx.notify());
        }
    }

    /// The tree's structure: the project's folder, and the children of the expanded folders.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.expansion = None;
        let needs_details = self.model.needs_details();
        self.files.update(cx, |files, cx| files.set_with_details(needs_details, cx));
        let root = self.tree_root();
        let (model, tree) = (&mut self.model, &self.tree);
        let ((roots, mut rows, expanded, empty), revision) = ProjectFiles::make(&self.files, cx, |folders, missing, cx| {
            model.folders = folders.clone();
            let empty = match model.pane {
                Pane::Open | Pane::Changed => model.paths.is_empty(),
                Pane::Packages | Pane::Production | Pane::Tests => !model.accepts(&root, true, false),
                Pane::Scratches => folders.get(&root).is_some_and(|folder| !folder.is_there),
                _ => false,
            };
            let mut rows = Presentation::default();
            let mut expanded = tree.read(cx).expanded().clone();
            let roots = if empty { vec![] } else { rows.build(root.clone(), &mut expanded, None, model) };
            missing.extend(rows.missing.drain());
            (roots, rows, expanded, empty)
        });
        self.revision = revision;
        rows.folders = self.model.folders.clone();
        self.tree.update(cx, |tree, cx| {
            let mut expanded = expanded;
            let selected = tree.selected().cloned();
            if let Some(id) = selected.as_ref()
                && let Some(parent) = rows.parents.get(id)
                && self.rows.borrow().parents.get(id) != Some(parent)
            {
                expanded.insert(parent.clone());
            }
            let compacted = selected.and_then(|p| rows.compacted.get(&p).cloned());
            self.present(rows);
            if &expanded != tree.expanded() {
                tree.set_expanded_set(expanded, cx);
            }
            tree.set_roots(roots, cx);
            if let Some(id) = compacted {
                tree.select(Some(id), cx);
            }
            tree.set_empty_text(empty.then(|| "Nothing to show".into()), cx);
        });
    }
}

impl ProjectView {
    /// The tree's rows, for the debug port.
    pub fn describe(&self, cx: &App) -> Vec<String> {
        let tree = self.tree.read(cx);
        let rows = self.rows.borrow();
        let row = |row: &jolt_ui::tree::TreeRow<MachinePathBuf>| {
            let mark = if tree.is_selected(&row.id) { "* " } else { "" };
            let location = rows.locations.get(&row.id).map(|text| format!("\t{}", text.trim())).unwrap_or_default();
            format!("{}{mark}{}{location}", "  ".repeat(row.depth), rows.name(&row.id))
        };
        tree.rows().iter().map(row).collect()
    }
}

/// The Project view's key context, for the plain keys of actions on its selection.
pub(crate) const KEY_CONTEXT: &str = "ProjectView";

impl Render for ProjectView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        use gpui::{InteractiveElement as _, ParentElement as _, Styled as _};
        gpui::div().key_context(KEY_CONTEXT).size_full().child(self.tree.clone())
    }
}

/// A row's cell (`ProjectViewNode` presentation): the project folder in bold with its location, a
/// folder or file with its icon, a changed file in its status's color.
fn project_cell(
    row: &jolt_ui::tree::TreeRow<MachinePathBuf>,
    root: &MachinePath,
    location: &gpui::SharedString,
    height: f32,
    rows: &Presentation,
    cx: &App,
) -> ColoredCell {
    /// `CopyPasteManager.CUT_COLOR`.
    const CUT: u32 = 0xA0A0A0;
    let theme = cx.theme();
    let foreground = tree_theme::foreground(theme);
    let is_root = row.id == root;
    let is_cut = rows.cut.contains(&row.id);
    let file = row.leaf && !rows.empty_folders.contains(&row.id) || rows.files_with_children.contains(&row.id);
    let cell = if row.id.as_os_str().is_empty() && crate::scratches::is_place(root) {
        ColoredCell::new(height).icon(opened_files::ICON)
    } else if row.id.as_os_str().is_empty() {
        ColoredCell::new(height).icon("expui/fileTypes/scratches.svg")
    } else if is_root {
        ColoredCell::new(height).icon(nodes::MODULE)
    } else {
        file_cell(&row.id, file, &rows.folders, height)
    };
    let cell = if rows.bigger_font { cell.font(CellFont::label(theme.ui_font_size + gpui::px(1.), cx)) } else { cell };
    let color = if is_cut { gpui::rgb(CUT).into() } else { file_color(&row.id, file, cx) };
    // `NodeRenderer`: the attributes for errors are the name's, not those of what follows it.
    let with_problems = |name: Fragment| match rows.with_problems.contains(&row.id).then(|| problem_attributes(cx)?.effect_color) {
        Some(Some(wave)) => name.wave(jolt_ui::hsla(wave)),
        _ => name,
    };
    if is_root && crate::scratches::is_place(root) {
        cell.append(with_problems(Fragment::bold(crate::scratches::PLACE, color)))
    } else if is_root {
        let name = root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| root.display().to_string());
        cell.append(with_problems(Fragment::bold(name, color))).append(Fragment::new(location.clone(), window::info_foreground(theme)))
    } else {
        let name = rows.name(&row.id);
        let cell = cell.append(with_problems(Fragment::new(name, color)));
        let cell = match rows.locations.get(&row.id) {
            Some(location) => cell.append(Fragment::new(location.clone(), window::info_foreground(theme))),
            None => cell,
        };
        if let Some(details) = rows.details.get(&row.id) {
            let muted = theme.color_chain(&["Component.infoForeground"], if theme.is_dark() { 0x787878 } else { 0x999999 });
            cell.append(Fragment::new("  ", foreground)).append(Fragment::new(details.clone(), muted).smaller())
        } else {
            cell
        }
    }
}

/// `AbstractTreeNode.FILESTATUS_ERRORS`: how files with errors look.
fn problem_attributes(cx: &App) -> Option<jolt_theme::TextAttributes> {
    cx.theme().ui_scheme().attributes_or_fallback("FILESTATUS_ERRORS").cloned()
}

/// The color of a file's or folder's name: its status's (`ProjectViewNode.getFileStatus`), else the tree's.
pub(crate) fn file_color(path: &MachinePath, file: bool, cx: &App) -> gpui::Hsla {
    let color = if file { FileStatuses::color(path, cx) } else { FileStatuses::folder_color(path, cx) };
    color.unwrap_or_else(|| tree_theme::foreground(cx.theme()))
}

/// The cell of a file or folder with its icon, before its name. A `height` of 0 only measures it.
pub(crate) fn file_cell(path: &MachinePath, file: bool, folders: &Folders, height: f32) -> ColoredCell {
    let excluded = height != 0. && folders.is_excluded(path);
    let icon = if !file && excluded {
        // `SourceRootIconProvider.getIconIfExcluded`.
        nodes::EXCLUDE_ROOT
    } else if !file {
        nodes::FOLDER
    } else if height == 0. {
        // ColoredCell.preferred_width only needs icon presence. Sniff file
        // contents for painted rows, never while measuring the entire tree.
        file_types::UNKNOWN
    } else {
        file_icon_for(path)
    };
    let cell = ColoredCell::new(height).icon(icon);
    // `calcFileLayerIcon`: a mark on an excluded file, unless its folder shows it.
    if excluded && file && !path.parent().is_some_and(|parent| folders.is_excluded(parent)) {
        return cell.icon_layer(nodes::EXCLUDED_FROM_COMPILE);
    }
    cell
}

/// The text after a node's name that tells where it is.
fn location(path: &MachinePath) -> gpui::SharedString {
    // `PresentationData.getLocationPrefix`: a space and a thin space before the location.
    format!(" \u{2009}{}", display_location(path)).into()
}

/// `~/Projects/jolt` style location for the root node.
fn display_location(path: &MachinePath) -> String {
    let home = std::env::var_os("HOME").map(MachinePathBuf::from);
    match home.as_deref().and_then(|home| path.strip_prefix(home).ok()) {
        Some(relative) => format!("~/{}", relative.display()),
        None => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expand_only_selected_subtree() {
        let root = MachinePathBuf::from("/p");
        let selected = root.join("src");
        let folders = [
            Folders::of_test(&root, &["src/", "other/"]),
            Folders::of_test(&selected, &["nested/", "cycle@"]),
            Folders::of_test(&selected.join("nested"), &[]),
        ];
        let model = Model { folders: folders.into_iter().reduce(Folders::and).unwrap(), ..Model::default() };
        let mut state = HashSet::from([root.clone()]);
        Presentation::default().build(root.clone(), &mut state, Some((&selected, usize::MAX)), &model);
        assert_eq!(state, HashSet::from([root.clone(), selected.clone(), selected.join("nested")]));
    }
}
