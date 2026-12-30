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
pub(crate) use scope::remove_exclude_folder;

mod dragging;
mod options;
mod presentation;
use presentation::Presentation;
pub(crate) use presentation::file_size;

pub(crate) fn scratch_dir() -> Option<PathBuf> {
    jolt_settings::scratch_folder()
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
use std::path::{Path, PathBuf};

use crate::analysis_ignore::Exclusions;
use crate::file_statuses::FileStatuses;
pub use crate::file_type::{file_icon, file_icon_for};
use crate::opened_files;
use gpui::{App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Render, Window};
use jolt_ui::ActiveTheme;
use jolt_ui::advanced_settings::{self, SHOW_SCRATCHES};
use jolt_ui::colored_text::{CellFont, ColoredCell, Fragment};
use jolt_ui::current_theme::{tree as tree_theme, window};
use jolt_ui::error_stripe::ErrorStripe;
use jolt_ui::icons::{file_types, nodes};
use jolt_ui::tree::{Tree, TreeEvent, TreeLayout, TreeNode};

/// Emitted when the user opens a file from the tree.
pub struct OpenFile(pub PathBuf);

pub struct SelectFile {
    pub path: PathBuf,
    pub preview: bool,
}
impl EventEmitter<SelectFile> for ProjectView {}

/// Emitted for a right click: the node it selected, if any, and where (`PopupHandler`).
pub struct ShowContextMenu {
    pub path: Option<PathBuf>,
    pub position: gpui::Point<gpui::Pixels>,
}

pub struct ProjectView {
    root: PathBuf,
    model: Model,
    rows: std::rc::Rc<std::cell::RefCell<Presentation>>,
    /// The files with errors.
    problem_files: HashSet<PathBuf>,
    states: HashMap<Pane, (HashSet<PathBuf>, Option<PathBuf>)>,
    follow: bool,
    single_files: bool,
    single_dirs: bool,
    last_active: Option<PathBuf>,
    /// Whether the option for the scratches is on; the setting that allows them may be off.
    shows_scratches: bool,
    tree: Entity<Tree<PathBuf>>,
    navigation: Option<gpui::Task<()>>,
    expansion: Option<gpui::Task<()>>,
    /// Looks for the files opened alone.
    look: Option<gpui::Task<()>>,
}

impl EventEmitter<jolt_ui::tree::TreeDrop<PathBuf>> for ProjectView {}
impl EventEmitter<jolt_ui::tree::FilesDrop<PathBuf>> for ProjectView {}
impl EventEmitter<OpenFile> for ProjectView {}
impl EventEmitter<ShowContextMenu> for ProjectView {}

impl Focusable for ProjectView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.tree.focus_handle(cx)
    }
}

/// What the project excludes, read again.
pub(crate) fn exclusions(root: &Path) -> std::sync::Arc<Exclusions> {
    Model::read(root).exclusions
}

impl ProjectView {
    pub fn new(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let location = location(&root);
        let bigger_font = jolt_ui::advanced_settings::BIGGER_FONT_IN_PROJECT_VIEW.is_on();
        let rows = std::rc::Rc::new(std::cell::RefCell::new(Presentation { bigger_font, ..Presentation::default() }));
        let renderer = {
            let rows = rows.clone();
            let (root, location) = (root.clone(), location.clone());
            move |row: &jolt_ui::tree::TreeRow<PathBuf>, state: jolt_ui::tree::CellState, _: &mut Window, cx: &mut App| {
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
                rows.exclusions.is_excluded(path, path.is_dir()).then(|| non_project_color(cx))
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
        cx.subscribe(&tree, |_, _, event: &jolt_ui::tree::TreeDrop<PathBuf>, cx| cx.emit(event.clone())).detach();
        cx.subscribe(&tree, |_, _, event: &jolt_ui::tree::FilesDrop<PathBuf>, cx| cx.emit(event.clone())).detach();
        cx.subscribe(&tree, |this, tree, event: &TreeEvent<PathBuf>, cx| match event {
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
            TreeEvent::SelectionChanged(_) => cx.notify(),
            TreeEvent::Opened(_) | TreeEvent::Entered(_) | TreeEvent::Edited { .. } => {}
        })
        .detach();
        crate::edit_source::on_enter(&tree, |_: &Self, path, _| path.is_file(), Self::open, cx);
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
        let view = Self {
            rows,
            problem_files: HashSet::new(),
            root: root.clone(),
            tree,
            navigation: None,
            expansion: None,
            look: None,
            model: Model::read(&root),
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
            view.tree.update(cx, |tree, cx| tree.expand_all_of([PathBuf::new()], cx));
            view.look_for_opened(cx);
        }
        view.rebuild(cx);
        view
    }

    fn open(&mut self, path: &PathBuf, focus: bool, cx: &mut Context<Self>) {
        self.navigation = None;
        if focus {
            cx.emit(OpenFile(path.clone()));
        } else {
            cx.emit(SelectFile { path: path.clone(), preview: false });
        }
    }

    /// `EditSourceAction`: opens the selected files.
    pub(crate) fn edit_source(&mut self, cx: &mut Context<Self>) {
        for path in crate::edit_source::selected_sources(self.tree.read(cx), |path| path.is_file()) {
            self.open(&path, true, cx);
        }
    }

    /// How the view orders files, by its options.
    pub(crate) fn order(&self) -> (Sort, bool) {
        (self.model.sort, self.model.mix_folders)
    }

    /// Puts files and folders in the view's order.
    pub(crate) fn sort_files(&self, entries: &mut Vec<(PathBuf, bool)>) {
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
        let look = cx.background_spawn(async { opened_files::listed().into_iter().filter(|file| !file.is_file()).collect::<Vec<_>>() });
        self.look = Some(cx.spawn(async move |this, cx| {
            let gone = look.await;
            this.update(cx, |this, cx| {
                let mut files = opened_files::listed();
                files.retain(|file| !gone.contains(file));
                this.show_opened(files, cx);
            })
            .ok();
        }));
    }

    fn show_opened(&mut self, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.model.opened != files {
            self.model.opened = files;
            self.rebuild(cx);
        }
    }

    /// Adds those of the files in the editors that aren't scratch files to the list of files opened alone.
    fn add_opened(&mut self, mut files: Vec<PathBuf>, cx: &mut Context<Self>) {
        files.retain(|file| !file.starts_with(&self.root) && !self.model.opened.contains(file));
        if files.is_empty() {
            return;
        }
        opened_files::add(files.iter().cloned());
        let mut shown = opened_files::listed();
        shown.retain(|file| files.contains(file) || self.model.opened.contains(file));
        self.tree.update(cx, |tree, cx| tree.expand_all_of([PathBuf::new()], cx));
        self.show_opened(shown, cx);
    }

    /// Those of `files` that are in the list of files opened alone.
    pub(crate) fn opened_among(&self, files: &[PathBuf]) -> Vec<PathBuf> {
        files.iter().filter(|file| self.model.opened.contains(file)).cloned().collect()
    }

    /// Takes files off that list.
    pub(crate) fn remove_opened(&mut self, files: &[PathBuf], cx: &mut Context<Self>) {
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

    fn scroll_to_source(&self, path: PathBuf, cx: &mut Context<Self>) {
        let preview = Self::preview_enabled(cx);
        if (preview || self.single_files)
            && path.metadata().is_ok_and(|m| m.is_file() && m.len() <= jolt_editor::document::INTELLISENSE_LIMIT)
            && file_icon_for(&path) != file_types::UNKNOWN
        {
            cx.emit(SelectFile { path, preview });
        }
    }

    /// Whether the tree is scrolled away from its top.
    pub fn is_scrolled(&self, cx: &App) -> bool {
        self.tree.read(cx).is_scrolled()
    }

    /// Where a popup for the selection shows, in window coordinates.
    pub fn popup_location(&self, cx: &App) -> Option<gpui::Point<gpui::Pixels>> {
        self.tree.read(cx).popup_location()
    }

    pub fn selected<'a>(&self, cx: &'a App) -> Option<&'a Path> {
        self.tree.read(cx).selected().filter(|p| !p.as_os_str().is_empty()).map(PathBuf::as_path)
    }

    /// Every selected file and folder, in the order they were selected (`getSelectedPaths`).
    pub fn selection(&self, cx: &App) -> Vec<PathBuf> {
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
        self.model.set_paths(&self.root, FileStatuses::changed(cx).map(Path::to_owned));
    }

    fn tree_root(&self) -> PathBuf {
        if self.pane() == Pane::Scratches
            && let Some(config) = jolt_settings::config_dir()
        {
            return config.join("scratches");
        }
        self.root.clone()
    }
    /// Whether it always selects the opened file (`isAutoscrollFromSource`).
    pub fn follows_editor(&self) -> bool {
        self.follow
    }

    /// The panes that can show `path` (`ProjectViewSelectInTarget.canSelect`, `ScopePaneSelectInTarget.isSubIdSelectable`); the
    /// scopes are for files. `tabs` are the open files.
    pub fn panes_with(&self, path: &Path, tabs: Vec<PathBuf>, cx: &App) -> Vec<Pane> {
        let is_dir = path.is_dir();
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
                model.accepts(path, is_dir)
            }
        };
        Pane::ALL.into_iter().filter(|pane| accepts(*pane)).collect()
    }

    pub fn switch(&mut self, pane: Pane, tabs: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.pane() == pane {
            return;
        }
        let tree = self.tree.read(cx);
        self.states.insert(self.pane(), (tree.expanded().clone(), tree.selected().cloned()));
        self.model.pane = pane;
        self.model.paths.clear();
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
                expanded.extend(self.model.paths.iter().filter(|p| p.is_dir()).cloned())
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
                let added = self.model.paths.difference(&old).filter(|p| p.is_dir()).cloned();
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
            self.tree.update(cx, |tree, cx| tree.expand_all_of([PathBuf::new()], cx));
            if self.is_of_scratches() {
                return self.rebuild(cx);
            }
            anchor = dir;
        }
        if !anchor.is_dir() && !self.rows.borrow().files_with_children.contains(&anchor) {
            return;
        }
        let mut expanded = self.tree.read(cx).expanded().clone();
        let root = self.tree_root();
        let model = self.model.clone();
        // `TreeUtil.promiseExpandRecursively` expands as it visits, so the tree grows level by level
        // rather than all at once at the end of a long walk.
        self.expansion = Some(cx.spawn(async move |this, cx| {
            let mut depth = 1;
            loop {
                let (root, anchor, model) = (root.clone(), anchor.clone(), model.clone());
                let (next, roots, rows) = cx
                    .background_spawn(async move {
                        let mut rows = Presentation::default();
                        let roots = rows.build(root, &mut expanded, Some((&anchor, depth)), &model);
                        (expanded, roots, rows)
                    })
                    .await;
                // Done once the walk listed no folder at this depth.
                let done = rows.deepest < depth;
                expanded = next.clone();
                let applied = this.update(cx, |this, cx| {
                    this.present(rows);
                    this.tree.update(cx, |tree, cx| {
                        tree.set_expanded_set(next, cx);
                        tree.set_roots(roots, cx);
                    });
                });
                if applied.is_err() || done {
                    break;
                }
                depth += 1;
            }
        }));
    }

    /// Reads the folders again and selects `path`, its folders expanded (`ProjectView.selectPsiElement`).
    pub fn select(&mut self, path: &Path, cx: &mut Context<Self>) {
        let mut root = self.tree_root();
        let is_opened = self.pane() == Pane::Project && self.model.opened.iter().any(|file| file == path);
        if is_opened {
            self.tree.update(cx, |tree, cx| tree.expand_all_of([PathBuf::new()], cx));
        } else if self.pane() == Pane::Project
            && !self.model.hide_scratches
            && let Some(s) = scratch_dir()
            && path.starts_with(&s)
        {
            root = s;
            self.tree.update(cx, |tree, cx| tree.expand_all_of([PathBuf::new()], cx));
        }
        if !is_opened && (!path.starts_with(&root) || !self.model.accepts(path, path.is_dir())) {
            return;
        }
        let folders: Vec<PathBuf> =
            path.ancestors().skip(1).take_while(|folder| folder.starts_with(&root)).map(Path::to_path_buf).collect();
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

    /// What the project excludes, as last read.
    pub(crate) fn exclusions(&self) -> std::sync::Arc<Exclusions> {
        self.model.exclusions.clone()
    }

    /// Reads the folders again (`ProjectView.refresh`).
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.is_of_scratches() {
            self.look_for_opened(cx);
        }
        self.rebuild(cx);
    }

    /// Reads the folders again after files have been given other names or places. One that keeps its folder is the same node.
    pub(crate) fn relocated(&mut self, moves: &[(PathBuf, PathBuf)], cx: &mut Context<Self>) {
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
        self.rebuild(cx);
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
        rows.mark_problems(self.problem_files.iter().filter(|file| self.model.accepts(file, false)), &self.root);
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
    pub(crate) fn set_cut(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let cut: HashSet<_> = paths.into_iter().collect();
        if self.rows.borrow().cut != cut {
            self.rows.borrow_mut().cut = cut;
            self.tree.update(cx, |_, cx| cx.notify());
        }
    }

    /// Reads the folders again if any that shows its children has changed.
    pub(crate) fn files_changed(&mut self, changes: &crate::file_watcher::Changes, cx: &mut Context<Self>) {
        let root = self.tree_root();
        let expanded = self.tree.read(cx).expanded();
        let rows = self.tree.read(cx).rows();
        // Whether a closed folder has children shows too.
        let is_other = |folder: &Path| {
            let is_empty = self.rows.borrow().empty_folders.contains(folder);
            (is_empty || rows.iter().any(|row| row.id == folder)) && is_empty != self.model.is_empty(folder)
        };
        let shown = |folder: &Path| {
            folder == root || expanded.contains(folder) || self.rows.borrow().parents.contains_key(folder) || is_other(folder)
        };
        let changed = changes.files.iter().any(|file| {
            file.path.parent().is_some_and(shown) || file.path.file_name().is_some_and(|name| name == crate::analysis_ignore::FILE_NAME)
        });
        if changed || changes.concern(&root) {
            self.rebuild(cx);
        }
    }

    /// The tree's structure: the project's folder, and the children of the expanded folders.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.expansion = None;
        // The files that name exclusions may have changed.
        self.model.exclusions = exclusions(&self.root);
        let exclusions = self.model.exclusions.clone();
        self.tree.update(cx, |tree, cx| {
            let root = self.tree_root();
            let empty = match self.pane() {
                Pane::Open | Pane::Changed => self.model.paths.is_empty(),
                Pane::Packages | Pane::Production | Pane::Tests => !self.model.accepts(&root, true),
                Pane::Scratches => !root.is_dir(),
                _ => false,
            };
            let mut rows = Presentation::default();
            let mut expanded = tree.expanded().clone();
            let roots = if empty { vec![] } else { rows.build(root, &mut expanded, None, &self.model) };
            let selected = tree.selected().cloned();
            if let Some(id) = selected.as_ref()
                && let Some(parent) = rows.parents.get(id)
                && self.rows.borrow().parents.get(id) != Some(parent)
            {
                expanded.insert(parent.clone());
            }
            let compacted = selected.and_then(|p| rows.compacted.get(&p).cloned());
            rows.exclusions = exclusions;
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
        let row = |row: &jolt_ui::tree::TreeRow<PathBuf>| {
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
    row: &jolt_ui::tree::TreeRow<PathBuf>,
    root: &Path,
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
        file_cell(&row.id, file, &rows.exclusions, height)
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
pub(crate) fn file_color(path: &Path, file: bool, cx: &App) -> gpui::Hsla {
    let color = if file { FileStatuses::color(path, cx) } else { FileStatuses::folder_color(path, cx) };
    color.unwrap_or_else(|| tree_theme::foreground(cx.theme()))
}

/// The cell of a file or folder with its icon, before its name. A `height` of 0 only measures it.
pub(crate) fn file_cell(path: &Path, file: bool, exclusions: &Exclusions, height: f32) -> ColoredCell {
    let excluded = height != 0. && exclusions.is_excluded(path, !file);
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
    if excluded && file && !path.parent().is_some_and(|parent| exclusions.is_excluded(parent, true)) {
        return cell.icon_layer(nodes::EXCLUDED_FROM_COMPILE);
    }
    cell
}

/// File names IntelliJ hides by default (`FileTypeManagerImpl.DEFAULT_IGNORED`).
const IGNORED: &[&str] = &[
    "*.pyc",
    "*.pyo",
    "*.rbc",
    "*.yarb",
    "*~",
    ".DS_Store",
    ".git",
    ".hg",
    ".mypy_cache",
    ".pytest_cache",
    ".ruff_cache",
    ".svn",
    "CVS",
    "__pycache__",
    "_svn",
    "vssver.scc",
    "vssver2.scc",
];

pub(crate) fn is_ignored(name: &str) -> bool {
    IGNORED.iter().any(|pattern| match pattern.strip_prefix('*') {
        Some(suffix) => name.ends_with(suffix),
        None => name == *pattern,
    })
}

/// The visible entries, before scope filtering and sorting.
pub(crate) fn list_dir(dir: &Path) -> Vec<(PathBuf, bool)> {
    entries(dir).collect()
}

fn entries(dir: &Path) -> impl Iterator<Item = (PathBuf, bool)> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().filter_map(Result::ok);
    entries.filter(|entry| !is_ignored(&entry.file_name().to_string_lossy())).map(|entry| {
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false) || entry.path().is_dir();
        (entry.path(), is_dir)
    })
}

/// The text after a node's name that tells where it is.
fn location(path: &Path) -> gpui::SharedString {
    // `PresentationData.getLocationPrefix`: a space and a thin space before the location.
    format!(" \u{2009}{}", display_location(path)).into()
}

/// `~/Projects/jolt` style location for the root node.
fn display_location(path: &Path) -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from);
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
        let root = std::env::temp_dir().join(format!("jolt-expand-{}", std::process::id()));
        let selected = root.join("src");
        std::fs::create_dir_all(selected.join("nested")).unwrap();
        std::fs::create_dir(root.join("other")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&root, selected.join("cycle")).unwrap();
        let mut state = HashSet::from([root.clone()]);
        Presentation::default().build(root.clone(), &mut state, Some((&selected, usize::MAX)), &Model::default());
        assert_eq!(state, HashSet::from([root.clone(), selected.clone(), selected.join("nested")]));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn ignores_default_patterns() {
        assert!(is_ignored(".git"));
        assert!(is_ignored("module.pyc"));
        assert!(is_ignored("notes~"));
        assert!(!is_ignored(".gitignore"));
    }
}
