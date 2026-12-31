// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/problemsView/ui/src/com/intellij/analysis/problemsView/toolWindow/ProblemsView.java
// - platform/problemsView/ui/src/com/intellij/analysis/problemsView/toolWindow/ProblemsViewPanel.java
// - platform/problemsView/ui/src/com/intellij/analysis/problemsView/toolWindow/HighlightingPanel.kt
// - platform/problemsView/ui/src/com/intellij/analysis/problemsView/toolWindow/Root.kt
// - platform/problemsView/ui/src/com/intellij/analysis/problemsView/toolWindow/FileNode.kt
// - platform/problemsView/ui/src/com/intellij/analysis/problemsView/toolWindow/ProblemNode.kt
// - platform/problemsView/ui/src/com/intellij/analysis/problemsView/toolWindow/NodeAction.kt
// - platform/problemsView/ui/src/com/intellij/analysis/problemsView/toolWindow/ShowProblemsViewQuickFixesAction.kt

//! The Problems tool window: the problems of the selected editor's file, and the errors that were
//! found in the project's files.

mod model;

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, ParentElement as _, Pixels, Point, Render,
    SharedString, Styled as _, Subscription, Task, WeakEntity, Window, div, prelude::*, px,
};
use jolt_editor::{ContextAction, Diagnostic, Document, Editor};
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::current_theme::{tree, window as window_theme};
use jolt_ui::icons::general;
use jolt_ui::list_popup::{ListEntry, ListItem};
use jolt_ui::popup_menu::{ActionGroups, ActionKeystrokes, ActionTexts, MenuEntry, MenuIcon, MenuItem};
use jolt_ui::speed_search::SpeedSearchHost as _;
use jolt_ui::tree::{CellState, Tree, TreeEvent, TreeLayout, TreeRow};
use jolt_ui::{ActionButton, ActiveTheme as _, PerformAction, action_toolbar::ActionToolbar, splitter::Splitter};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::editor_area::EditorArea;
use crate::language_servers::{LanguageServers, ProblemsChanged};
use crate::usage_preview::{Previewed, UsagePreview};
use crate::workers;
use model::{FileProblems, NodeId, Place, Problem, State};

/// `OnePixelSplitter(false, .5f, .1f, .9f)`.
const PROPORTIONS: (f32, f32) = (0.1, 0.9);
/// `ScrollableContentBorder`'s line on the scroll pane's side toward the toolbar.
const TOOLBAR_GAP: f32 = 1.;
/// `mySelectionAlarm`'s delay.
const SELECTION_DELAY: Duration = Duration::from_millis(50);
/// `ActionPlaces.PROBLEMS_VIEW_TOOLBAR` and `PROBLEMS_VIEW_POPUP`.
const TOOLBAR: Option<&str> = Some("ProblemsViewToolbar");
const POPUP: &str = "ProblemsViewPopup";

const QUICK_FIXES: &str = "ProblemsView.QuickFixes";
const COPY: &str = "ProblemsView.CopyProblemDescription";
const SHOW_PREVIEW: &str = "ProblemsView.ShowPreview";
const AUTOSCROLL: &str = "ProblemsView.AutoscrollToSource";
const PREVIEW_TAB: &str = "ProblemsView.OpenInPreviewTab";
const BY_SEVERITY: &str = "ProblemsView.SortBySeverity";
const BY_NAME: &str = "ProblemsView.SortByName";
const GROUP: &str = "ProblemsView.GroupByToolId";
/// Before a severity's value, the ID of the action that shows and hides its problems.
const SEVERITY: &str = "severity:";

/// The tool window's tabs (`ProblemsViewTab.getTabId`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tab {
    CurrentFile,
    ProjectErrors,
}

impl Tab {
    pub const ALL: [Self; 2] = [Self::CurrentFile, Self::ProjectErrors];

    fn id(self) -> &'static str {
        match self {
            Self::CurrentFile => "CurrentFile",
            Self::ProjectErrors => "ProjectErrors",
        }
    }

    pub fn title(self, cx: &App) -> SharedString {
        message(if self == Self::CurrentFile { "problems.view.highlighting" } else { "problems.view.project" }, &[], cx)
    }
}

pub(crate) enum ProblemsViewEvent {
    /// Go to a place, or to a file, with the focus or without.
    Open(MachinePathBuf, Option<usize>, bool),
    /// Show a place without the focus, in the preview tab or not.
    Show(MachinePathBuf, Option<usize>, bool),
    ContextMenu(Point<Pixels>),
    /// The View Options popup, at its button.
    Options(Point<Pixels>),
    /// The fixes of a problem, in a popup there.
    Fixes {
        editor: Entity<Editor>,
        offset: usize,
        fixes: Vec<ContextAction>,
        position: Point<Pixels>,
    },
}

fn message(key: &str, args: &[&str], cx: &App) -> SharedString {
    ActionTexts::message("messages.ProblemsViewBundle", key, args, cx).unwrap_or_default()
}

fn action_text(id: &str, cx: &App) -> SharedString {
    ActionTexts::text(id, None, cx).unwrap_or_default()
}

/// The selected editor's file as the File tab shows it.
struct CurrentFile {
    path: Arc<MachinePathBuf>,
    editor: Entity<Editor>,
    /// What was listed: other problems are another list.
    listed: Rc<Vec<Diagnostic>>,
    _changes: Subscription,
}

pub(crate) struct ProblemsView {
    root: MachinePathBuf,
    area: WeakEntity<EditorArea>,
    servers: Entity<LanguageServers>,
    state: State,
    current: Option<CurrentFile>,
    file: Panel,
    project: Panel,
    selected: Tab,
    /// Docked at a side: the toolbar and the preview are above and below.
    vertical: bool,
    /// The last problem whose fixes were asked for, and what came.
    fixes: Option<(NodeId, Vec<ContextAction>)>,
    asking: Option<Task<()>>,
    selection: Option<Task<()>>,
    /// The file without an editor whose document was read last, for the places of its problems, and the reading of the next one.
    read: Option<(MachinePathBuf, Arc<Document>)>,
    reading: Option<Task<()>>,
}

/// A tab's tree (`ProblemsViewPanel`).
struct Panel {
    files: Vec<FileProblems>,
    tree: Entity<Tree<NodeId>>,
    preview: Entity<UsagePreview>,
    /// The preview shows something.
    previews: bool,
}

impl Panel {
    fn count(&self) -> usize {
        self.files.iter().map(|file| file.problems.len()).sum()
    }

    fn problem(&self, id: &NodeId) -> Option<&Problem> {
        self.files.iter().filter(|file| file.path == *id.path()).flat_map(|file| &file.problems).find(|problem| problem.id() == *id)
    }

    fn set_files(&mut self, files: Vec<FileProblems>, cx: &mut App) {
        // `fileAppeared` expands a new file.
        let new = files.iter().filter(|file| !self.files.iter().any(|known| known.path == file.path));
        let new: Vec<_> = new.map(|file| NodeId::File(file.path.clone())).collect();
        self.files = files;
        self.tree.update(cx, |tree, cx| {
            // `TreeUtil.promiseExpand`; a file that has gone is no longer expanded.
            let mut expanded: HashSet<_> = tree.expanded().clone();
            expanded.retain(|id| self.files.iter().any(|file| file.path == *id.path()));
            expanded.extend(new);
            tree.set_expanded_set(expanded, cx);
            tree.set_roots(self.files.iter().map(FileProblems::node).collect(), cx);
        });
    }
}

impl EventEmitter<ProblemsViewEvent> for ProblemsView {}

impl ProblemsView {
    pub fn new(root: MachinePathBuf, area: &Entity<EditorArea>, servers: Entity<LanguageServers>, cx: &mut Context<Self>) -> Self {
        let state = State::load(&root);
        cx.observe(area, |this, _, cx| this.follow_editor(cx)).detach();
        cx.subscribe(&servers, |this, _, _: &ProblemsChanged, cx| this.list_errors(cx)).detach();
        cx.observe(&servers, |this, _, cx| this.update_status(cx)).detach();
        let mut view = Self {
            file: Self::panel(Tab::CurrentFile, area, cx),
            project: Self::panel(Tab::ProjectErrors, area, cx),
            selected: Tab::ALL.into_iter().find(|tab| tab.id() == state.selected_tab_id).unwrap_or(Tab::CurrentFile),
            root,
            area: area.downgrade(),
            servers,
            state,
            current: None,
            vertical: false,
            fixes: None,
            asking: None,
            selection: None,
            read: None,
            reading: None,
        };
        view.update_status(cx);
        view
    }

    fn panel(tab: Tab, area: &Entity<EditorArea>, cx: &mut Context<Self>) -> Panel {
        let view = cx.weak_entity();
        let tree = cx.new(|cx| {
            let (width_view, text_view) = (view.clone(), view.clone());
            let renderer = move |row: &TreeRow<NodeId>, state: CellState, _: &mut Window, cx: &mut App| match view.upgrade() {
                Some(view) => {
                    let cell = view.read(cx).cell(tab, &row.id, state.row_height, cx);
                    jolt_ui::tree::paint_element(jolt_ui::speed_search::highlight(cell, usize::MAX, state.speed_search.as_deref()))
                }
                None => jolt_ui::tree::paint_nothing(),
            };
            let mut tree = Tree::new(TreeLayout::from_theme(cx), renderer, cx).root_handles(tab == Tab::ProjectErrors).restores_selection();
            tree.set_multiple_selection(true);
            tree.set_cell_width(move |row, window, cx| {
                width_view.upgrade().map_or(0., |view| view.read(cx).cell(tab, &row.id, 0., cx).preferred_width(window, cx))
            });
            tree.set_dynamic_search_text(move |id: &NodeId, cx| {
                text_view.upgrade().map(|view| view.read(cx).cell(tab, id, 0., cx).main_text(usize::MAX)).unwrap_or_default()
            });
            if tab == Tab::ProjectErrors {
                tree.set_empty_text(Some(message("problems.view.project.empty", &[], cx)), cx);
            }
            tree
        });
        cx.subscribe(&tree, move |this, _, event: &TreeEvent<NodeId>, cx| match event {
            TreeEvent::Activated(id) => this.open(tab, id, true, cx),
            TreeEvent::SelectionChanged(_) => this.selection_changed(tab, cx),
            TreeEvent::ContextMenu { position, .. } => cx.emit(ProblemsViewEvent::ContextMenu(*position)),
            _ => {}
        })
        .detach();
        // `getSelectedNode`: one of several.
        let has_source = move |this: &Self, id: &NodeId, cx: &App| this.lead(tab, cx).as_ref() == Some(id);
        crate::edit_source::on_enter(&tree, has_source, move |this, id, focus, cx| this.open(tab, id, focus, cx), cx);
        let preview = cx.new(|_| UsagePreview::new(area.downgrade()));
        Panel { files: Vec::new(), tree, preview, previews: false }
    }

    pub fn selected(&self) -> Tab {
        self.selected
    }

    /// How many problems a tab lists, for its title.
    pub fn count(&self, tab: Tab) -> usize {
        self.panel_of(tab).count()
    }

    fn panel_of(&self, tab: Tab) -> &Panel {
        if tab == Tab::CurrentFile { &self.file } else { &self.project }
    }

    pub fn select_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.selected != tab {
            self.selected = tab;
            self.state.selected_tab_id = tab.id().to_owned();
            self.state.save(&self.root);
            self.update_preview(tab, cx);
            self.ask_fixes(cx);
            cx.notify();
        }
    }

    /// `orientationChangedTo`.
    pub fn set_vertical(&mut self, vertical: bool, cx: &mut Context<Self>) {
        if self.vertical != vertical {
            self.vertical = vertical;
            cx.notify();
        }
    }

    pub fn current_file(&self) -> Option<&MachinePath> {
        self.current.as_ref().map(|current| current.path.as_path())
    }

    /// `HighlightingPanel.updateSelectedFile`: lists the problems of the selected editor's file.
    fn follow_editor(&mut self, cx: &mut Context<Self>) {
        let found = self.area.upgrade().and_then(|area| {
            let area = area.read(cx);
            let path = self.root.join(area.active_path()?);
            let editor = area.editors_of(&path).into_iter().next()?;
            Some((path, editor))
        });
        let shown = self.current.as_ref().map(|current| (current.path.as_path(), &current.editor));
        if shown == found.as_ref().map(|(path, editor)| (path.as_path(), editor)) {
            return;
        }
        let other_file = self.current.as_ref().map(|current| current.path.as_path()) != found.as_ref().map(|(path, _)| path.as_path());
        self.current = found.map(|(path, editor)| {
            let changes = cx.observe(&editor, |this, editor, cx| {
                let listed = this.current.as_ref().filter(|current| current.editor == editor).map(|current| &current.listed);
                if listed.is_some_and(|listed| !Rc::ptr_eq(listed, &editor.read(cx).shared_diagnostics())) {
                    this.list_file(cx);
                }
            });
            CurrentFile { path: Arc::new(path), editor, listed: Rc::default(), _changes: changes }
        });
        if other_file {
            // Another root, whose first problem is selected (`promiseSelectFirstLeaf`).
            self.file.tree.update(cx, |tree, cx| tree.select(None, cx));
            self.list_file(cx);
            let first = self.file.files.first().and_then(|file| file.problems.first()).map(Problem::id);
            self.file.tree.update(cx, |tree, cx| tree.select(first, cx));
        } else {
            self.list_file(cx);
        }
    }

    fn list_file(&mut self, cx: &mut Context<Self>) {
        let files = self.current.as_mut().map(|current| {
            let editor = current.editor.read(cx);
            current.listed = editor.shared_diagnostics();
            FileProblems::of_document(current.path.clone(), &current.listed, editor.document(), &self.state)
        });
        self.file.set_files(files.into_iter().filter(|file| !file.problems.is_empty()).collect(), cx);
        self.update_status(cx);
        self.problems_changed(Tab::CurrentFile, cx);
    }

    fn list_errors(&mut self, cx: &mut Context<Self>) {
        let errors = self.servers.read(cx).project_errors();
        let files: Vec<_> = errors.into_iter().map(|(path, errors)| FileProblems::of_errors(Arc::new(path), errors, &self.state)).collect();
        if self.project.files != files {
            self.project.set_files(files, cx);
            self.problems_changed(Tab::ProjectErrors, cx);
        }
    }

    fn problems_changed(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.selected == tab {
            self.ask_fixes(cx);
        }
        if self.panel_of(tab).previews {
            self.show_problems_in_preview(tab, cx);
        }
        cx.notify();
    }

    /// `HighlightingPanel.getCurrentStatus`: what the empty tree says.
    fn update_status(&mut self, cx: &mut Context<Self>) {
        let text = match &self.current {
            None => message("problems.view.highlighting.no.selected.file", &[], cx),
            Some(current) => {
                let name = current.path.file_name().unwrap_or_default().to_string_lossy();
                let analyzing = self.servers.read(cx).is_analyzing(&current.path);
                let key = if analyzing {
                    "problems.view.highlighting.problems.analyzing"
                } else {
                    "problems.view.highlighting.problems.not.found"
                };
                let title = message(key, &[&name], cx);
                if self.state.hide_by_severity.is_empty() {
                    title
                } else {
                    format!("{title}\n{}", message("problems.view.highlighting.problems.not.found.filter", &[], cx)).into()
                }
            }
        };
        self.file.tree.update(cx, |tree, cx| tree.set_empty_text(Some(text), cx));
    }

    /// `ProblemsView.selectHighlighterIfVisible`.
    pub fn select_problem(&mut self, path: &MachinePath, problem: &Diagnostic, cx: &mut Context<Self>) {
        let same = |found: &&Problem| {
            found.path.as_path() == path && found.place == Place::Characters(problem.range.clone()) && found.message == problem.message
        };
        let Some(problem) = self.file.files.iter().flat_map(|file| &file.problems).find(same) else { return };
        let (id, file) = (problem.id(), NodeId::File(problem.path.clone()));
        self.file.tree.update(cx, |tree, cx| {
            tree.expand_all_of([file], cx);
            tree.select_path(id, cx);
        });
    }

    fn lead(&self, tab: Tab, cx: &App) -> Option<NodeId> {
        self.panel_of(tab).tree.read(cx).selected().cloned()
    }

    /// The document of a file, from its editor or as it was read last.
    fn document(&self, path: &MachinePath, cx: &App) -> Option<Arc<Document>> {
        let open = self.area.upgrade()?.read(cx).cached_editor(path).map(|editor| editor.read(cx).document().clone());
        open.or_else(|| self.read.as_ref().filter(|(of, _)| of == path).map(|(_, document)| document.clone()))
    }

    /// Goes on once the document of the row's file is known, if the row's place depends on it.
    fn with_document(
        &mut self,
        tab: Tab,
        id: &NodeId,
        cx: &mut Context<Self>,
        go_on: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        let is_needed = matches!(self.panel_of(tab).problem(id), Some(Problem { place: Place::Positions(_), .. }));
        let path = (**id.path()).clone();
        let area = self.area.upgrade().filter(|area| is_needed && area.read(cx).cached_editor(&path).is_none());
        let Some(area) = area else { return go_on(self, cx) };
        let document = area.read(cx).buffers(cx).load(&path, cx);
        self.reading = workers::then(document, self, cx, |this, document, cx| {
            this.read = document.map(|document| (path, document));
            go_on(this, cx);
        });
    }

    /// Where a row leads in its file (`Node.getDescriptor`): a file's nowhere in it.
    fn offset(&self, tab: Tab, id: &NodeId, cx: &App) -> Option<usize> {
        match &self.panel_of(tab).problem(id)?.place {
            Place::Characters(range) => Some(range.start),
            Place::Positions(range) => jolt_lsp::to_offset(self.document(id.path(), cx)?.rope(), range.start),
        }
    }

    fn open(&mut self, tab: Tab, id: &NodeId, focus: bool, cx: &mut Context<Self>) {
        let of = id.clone();
        self.with_document(tab, id, cx, move |this, cx| {
            cx.emit(ProblemsViewEvent::Open((**of.path()).clone(), this.offset(tab, &of, cx), focus));
        });
    }

    fn opens_in_preview_tab(cx: &App) -> bool {
        cx.try_global::<jolt_settings::PreviewTabs>().is_some_and(|setting| setting.0)
    }

    fn selection_changed(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.selection = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SELECTION_DELAY).await;
            this.update(cx, |this, cx| {
                let show = move |this: &mut Self, cx: &mut Context<Self>| {
                    this.scroll_to_source(tab, cx);
                    this.update_preview(tab, cx);
                };
                match this.lead(tab, cx) {
                    Some(lead) => this.with_document(tab, &lead, cx, show),
                    None => show(this, cx),
                }
            })
            .ok();
        }));
        self.ask_fixes(cx);
        cx.notify();
    }

    /// `updateAutoscroll`: while the tab is active.
    fn scroll_to_source(&mut self, tab: Tab, cx: &mut Context<Self>) {
        let preview = Self::opens_in_preview_tab(cx);
        if self.state.show_preview || !(preview || self.state.autoscroll_to_source) || self.selected != tab {
            return;
        }
        let Some(id) = self.lead(tab, cx) else { return };
        cx.emit(ProblemsViewEvent::Show((**id.path()).clone(), self.offset(tab, &id, cx), preview));
    }

    /// `updatePreview`.
    fn update_preview(&mut self, tab: Tab, cx: &mut Context<Self>) {
        let selection: Vec<NodeId> = self.panel_of(tab).tree.read(cx).selection().into_iter().cloned().collect();
        let previewed = match selection.first().filter(|_| self.state.show_preview) {
            None => Previewed::Nothing,
            Some(first) if selection.iter().any(|id| id.path() != first.path()) => Previewed::SeveralProblems,
            Some(first) => {
                let place = self.offset(tab, first, cx).map(|offset| (offset, offset));
                Previewed::Usages(first.path().clone(), place.into_iter().collect())
            }
        };
        let shows = previewed != Previewed::Nothing;
        let panel = if tab == Tab::CurrentFile { &mut self.file } else { &mut self.project };
        panel.previews = shows;
        let buffers = self.area.upgrade().map(|area| area.read(cx).buffers(cx)).unwrap_or_default();
        panel.preview.update(cx, |preview, cx| preview.show(previewed, buffers, cx));
        if shows {
            self.show_problems_in_preview(tab, cx);
        }
        cx.notify();
    }

    fn show_problems_in_preview(&self, tab: Tab, cx: &mut Context<Self>) {
        let Some(id) = self.lead(tab, cx) else { return };
        let path = id.path();
        let open = self.area.upgrade().and_then(|area| area.read(cx).cached_editor(path));
        let problems = match open {
            Some(editor) => editor.read(cx).shared_diagnostics(),
            None => {
                let document = self.document(path, cx);
                let of_file = self.panel_of(tab).files.iter().filter(|file| file.path == *path).flat_map(|file| &file.problems);
                let found = of_file.filter_map(|problem| {
                    let range = match &problem.place {
                        Place::Characters(range) => range.clone(),
                        Place::Positions(range) => jolt_lsp::to_range(document.as_ref()?.rope(), *range)?,
                    };
                    let message = problem.message.clone();
                    Some(Diagnostic { range, severity: problem.severity, tag: None, tooltip: Default::default(), message })
                });
                Rc::new(found.collect())
            }
        };
        self.panel_of(tab).preview.update(cx, |preview, cx| preview.set_problems(problems, cx));
    }

    pub fn document_changed(
        &mut self,
        path: &MachinePath,
        source: &Entity<Editor>,
        change: &jolt_editor::DocumentChange,
        cx: &mut Context<Self>,
    ) {
        for panel in [&self.file, &self.project] {
            panel.preview.update(cx, |preview, cx| preview.document_changed(path, source, change, cx));
        }
    }

    /// Asks for the fixes of the selected problem, which is when its action is known to be enabled.
    fn ask_fixes(&mut self, cx: &mut Context<Self>) {
        let id = self.lead(Tab::CurrentFile, cx).filter(|_| self.selected == Tab::CurrentFile);
        let problem = id.as_ref().and_then(|id| self.file.problem(id)).cloned();
        let asked = problem.zip(self.current.as_ref()).and_then(|(problem, current)| {
            let Place::Characters(range) = &problem.place else { return None };
            let same = |found: &&Diagnostic| found.range == *range && found.message == problem.message;
            let diagnostic = current.listed.iter().find(same)?.clone();
            current.editor.clone().update(cx, |editor, cx| editor.problem_fixes(&diagnostic, cx))
        });
        let (Some(id), Some(asked)) = (id, asked) else {
            (self.fixes, self.asking) = (None, None);
            return;
        };
        if self.fixes.as_ref().is_some_and(|(known, _)| *known != id) {
            self.fixes = None;
        }
        self.asking = Some(cx.spawn(async move |this, cx| {
            let found = asked.await;
            this.update(cx, |this, cx| {
                this.fixes = (!found.is_empty()).then_some((id, found));
                cx.notify();
            })
            .ok();
        }));
    }

    /// `ShowProblemsViewQuickFixesAction`: at its button, or else under the selected row.
    fn show_fixes(&mut self, position: Option<Point<Pixels>>, cx: &mut Context<Self>) -> bool {
        let Some((id, fixes)) = self.fixes.clone() else { return false };
        let position = position.or_else(|| self.file.tree.read(cx).popup_location());
        let (Some(current), Some(position), Some(offset)) = (&self.current, position, self.offset(Tab::CurrentFile, &id, cx)) else {
            return false;
        };
        cx.emit(ProblemsViewEvent::Fixes { editor: current.editor.clone(), offset, fixes, position });
        true
    }

    fn change(&mut self, change: impl FnOnce(&mut State), cx: &mut Context<Self>) {
        let was_empty = self.file.files.is_empty();
        change(&mut self.state);
        self.state.save(&self.root);
        self.list_file(cx);
        // "Workaround to expand a root without handle".
        if was_empty {
            self.file.tree.update(cx, |tree, cx| tree.expand_all(cx));
        }
        self.project.files.clear();
        self.list_errors(cx);
        cx.notify();
    }

    /// Runs one of the view's actions; false for another's.
    pub fn perform(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let tab = self.selected;
        match id {
            QUICK_FIXES => return self.show_fixes(None, cx),
            COPY | "$Copy" => {
                let panel = self.panel_of(tab);
                let selection = panel.tree.read(cx).selection();
                let texts: Vec<_> = selection.into_iter().filter_map(|id| Some(panel.problem(id)?.message.to_string())).collect();
                let text = match &texts[..] {
                    [] => return false,
                    [text] => text.clone(),
                    several => several.iter().map(|text| format!("{text}\n")).collect(),
                };
                jolt_ui::clipboard::write(text, cx);
            }
            "EditSource" => match self.lead(tab, cx) {
                Some(id) => self.open(tab, &id, true, cx),
                None => return false,
            },
            SHOW_PREVIEW => {
                self.state.show_preview = !self.state.show_preview;
                self.state.save(&self.root);
                self.update_preview(tab, cx);
            }
            AUTOSCROLL => {
                self.state.autoscroll_to_source = !self.state.autoscroll_to_source;
                self.state.save(&self.root);
                self.scroll_to_source(tab, cx);
            }
            PREVIEW_TAB => {
                let on = !Self::opens_in_preview_tab(cx);
                cx.set_global(jolt_settings::PreviewTabs(on));
                jolt_settings::save(cx);
                self.scroll_to_source(tab, cx);
            }
            BY_SEVERITY => self.change(|state| state.sort_by_severity = !state.sort_by_severity, cx),
            BY_NAME => self.change(|state| state.sort_by_name = !state.sort_by_name, cx),
            "ExpandAll" if tab == Tab::ProjectErrors => self.project.tree.update(cx, |tree, cx| tree.expand_all(cx)),
            "CollapseAll" if tab == Tab::ProjectErrors => self.project.tree.update(cx, |tree, cx| tree.collapse_to_top(cx)),
            "SpeedSearch" => self.panel_of(tab).tree.clone().update(cx, |tree, cx| tree.start_search("", window, cx)),
            _ => match id.strip_prefix(SEVERITY).and_then(|value| value.parse().ok()) {
                Some(severity) => self.change(|state| state.toggle_severity(severity), cx),
                None => return false,
            },
        }
        true
    }

    /// The View Options popup (`ProblemsView.Options`).
    pub fn option_entries(&self, cx: &App) -> Vec<ListEntry> {
        let item = |id: &str, on: bool| ListEntry::Item(ListItem::new(id.to_owned(), action_text(id, cx)).toggle(on));
        let header = |key: &str| ListEntry::Header(ActionTexts::message("messages.ActionsBundle", key, &[], cx).unwrap_or_default());
        let by_name = item(BY_NAME, self.state.sort_by_name);
        if self.selected == Tab::ProjectErrors {
            return vec![header("group.ProblemsView.SortBy.text"), by_name];
        }
        // `SeverityFiltersActionGroup`.
        let severity = |value: i32, text: SharedString| {
            let shown = !self.state.hide_by_severity.contains(&value);
            ListEntry::Item(ListItem::new(format!("{SEVERITY}{value}"), text).toggle(shown))
        };
        let name = |key: &str| ActionTexts::message("messages.InspectionsBundle", key, &[], cx).unwrap_or_default();
        vec![
            header("group.ProblemsView.Show.text"),
            severity(model::WARNING, name("warning.severity.capitalized")),
            severity(model::WEAK_WARNING, name("weak.warning.severity.capitalized")),
            severity(model::SERVER_PROBLEM, name("server.problem.severity.capitalized")),
            severity(model::TEXT_ATTRIBUTES, message("problems.view.highlighting.other.problems.show", &[], cx)),
            header("group.ProblemsView.SortBy.text"),
            item(BY_SEVERITY, self.state.sort_by_severity),
            by_name,
            ListEntry::Separator,
            // The servers' problems belong to no inspection: it would change nothing.
            ListEntry::Item(ListItem::new(GROUP, action_text(GROUP, cx)).toggle(false).unported()),
        ]
    }

    /// The tree's popup menu (`ProblemsView.ToolWindow.TreePopup`).
    pub fn menu_entries(&self, cx: &App) -> Vec<MenuEntry> {
        let panel = self.panel_of(self.selected);
        let selection = panel.tree.read(cx).selection();
        let problems = selection.iter().any(|id| matches!(id, NodeId::Problem(..)));
        jolt_ui::popup_menu::present(ActionGroups::entries_at("ProblemsView.ToolWindow.TreePopup", POPUP, cx), &|item: &mut MenuItem| {
            match item.id.as_ref() {
                QUICK_FIXES => {
                    item.set_enabled(self.fixes.is_some());
                    self.selected == Tab::CurrentFile
                }
                COPY => {
                    item.set_enabled(problems);
                    problems
                }
                "EditSource" => {
                    item.set_enabled(!selection.is_empty());
                    !selection.is_empty()
                }
                _ => false,
            }
        })
    }

    /// The gear's own actions (`ProblemsView.ToolWindow.SecondaryActions`).
    pub fn gear_entries(&self, cx: &App) -> Vec<MenuEntry> {
        let tree = self.panel_of(self.selected).tree.read(cx);
        let has_file = tree.selected().is_some();
        let previews = self.state.show_preview;
        let toggle = |id: &'static str, on: bool, enabled: bool| {
            let mut item = MenuItem::new(id, action_text(id, cx));
            item.icon = if on { MenuIcon::Checked } else { MenuIcon::Unchecked };
            item.set_enabled(enabled);
            MenuEntry::Item(item)
        };
        let mut entries = Vec::new();
        // The preview takes their place (`getAutoscrollToSource`, `getOpenInPreviewTab`).
        if !previews {
            entries.push(toggle(AUTOSCROLL, self.state.autoscroll_to_source, true));
            entries.push(toggle(PREVIEW_TAB, Self::opens_in_preview_tab(cx), true));
        }
        entries.push(toggle(SHOW_PREVIEW, previews, has_file));
        entries.push(MenuEntry::Separator);
        entries.push(crate::context_menus::speed_search_entry(!tree.rows().is_empty(), cx));
        entries.push(MenuEntry::Separator);
        entries
    }

    fn cell(&self, tab: Tab, id: &NodeId, row_height: f32, cx: &App) -> ColoredCell {
        let theme = cx.theme();
        let foreground = tree::foreground(theme);
        // `SimpleTextAttributes.GRAYED_ATTRIBUTES`.
        let gray = window_theme::info_foreground(theme);
        let cell = ColoredCell::new(row_height);
        let panel = self.panel_of(tab);
        match id {
            NodeId::File(path) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let folder = path.parent().map(crate::project_widget::path_to_display).unwrap_or_default();
                let count = panel.files.iter().find(|file| file.path == *path).map_or(0, |file| file.problems.len());
                let problems = message("problems.view.file.problems", &[&count.to_string()], cx);
                cell.icon(crate::project_view::file_icon_for(path))
                    .append(Fragment::new(name, foreground))
                    .append(Fragment::new(format!("  {folder}"), gray))
                    .append(Fragment::new(format!("  {problems}"), gray))
            }
            NodeId::Problem(..) => {
                let Some(problem) = panel.problem(id) else { return cell };
                let cell = match problem.severity.icon(true) {
                    Some(icon) => cell.icon(icon).icon_stroke(problem.severity.icon_color(theme)),
                    None => cell,
                };
                cell.append(Fragment::new(problem.text(), foreground)).append(Fragment::new(format!(" :{}", problem.line + 1), gray))
            }
        }
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.weak_entity();
        let action = |id: &'static str| {
            let view = view.clone();
            move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
                view.update(cx, |this, cx| this.perform(id, window, cx)).ok();
            }
        };
        let tree = self.panel_of(self.selected).tree.read(cx);
        let pressed = cx.theme().color_or("ActionButton.pressedBackground", 0x4E5157);
        let (options, fixes, vertical) = (view.clone(), view.clone(), self.vertical);
        let mut toolbar = ActionToolbar::new("problems-view-toolbar");
        if !self.vertical {
            toolbar = toolbar.vertical();
        }
        toolbar = toolbar.button(
            ActionButton::new("problems-options", "expui/general/show.svg")
                .action("ProblemsView.Options", TOOLBAR)
                .dropdown(true)
                .on_click_bounds(move |bounds, _, cx| {
                    // `ActionButton.showActionGroupPopup`, as in the Find tool window.
                    let position = gpui::point(bounds.left() + px(2.), bounds.bottom());
                    options.update(cx, |_, cx| cx.emit(ProblemsViewEvent::Options(position))).ok();
                }),
        );
        if self.selected == Tab::CurrentFile {
            toolbar = toolbar.button(
                ActionButton::new("problems-fixes", "expui/codeInsight/intentionBulb.svg")
                    .action(QUICK_FIXES, TOOLBAR)
                    .disabled(self.fixes.is_none())
                    .on_click_bounds(move |bounds, _, cx| {
                        // `AnchoredPoint.Anchor.BOTTOM_LEFT` and `TOP_RIGHT`.
                        let position = if vertical { bounds.bottom_left() } else { bounds.top_right() };
                        fixes.update(cx, |this, cx| this.show_fixes(Some(position), cx)).ok();
                    }),
            );
        }
        toolbar = toolbar.button(
            ActionButton::new("problems-preview", "expui/general/previewVertically.svg")
                .action(SHOW_PREVIEW, TOOLBAR)
                .disabled(tree.selected().is_none())
                .selected(self.state.show_preview, pressed, None)
                .on_click(action(SHOW_PREVIEW)),
        );
        if self.selected == Tab::ProjectErrors {
            // `DefaultTreeExpander.canExpand`, `canCollapse`.
            let empty = tree.rows().is_empty();
            toolbar = toolbar
                .button(
                    ActionButton::new("problems-expand", general::EXPAND_ALL)
                        .action("ExpandAll", TOOLBAR)
                        .disabled(empty)
                        .on_click(action("ExpandAll")),
                )
                .button(
                    ActionButton::new("problems-collapse", general::COLLAPSE_ALL)
                        .action("CollapseAll", TOOLBAR)
                        .disabled(empty)
                        .on_click(action("CollapseAll")),
                );
        }
        toolbar
    }
}

impl Focusable for ProblemsView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.panel_of(self.selected).tree.focus_handle(cx)
    }
}

impl Render for ProblemsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tree, preview, previews) = {
            let panel = self.panel_of(self.selected);
            (panel.tree.clone(), panel.preview.clone(), panel.previews)
        };
        // The splitter's first component is the toolbar with the tree.
        let first = div().size_full().flex().when(self.vertical, |d| d.flex_col()).child(self.toolbar(cx)).child(
            div()
                .map(|d| if self.vertical { d.border_t(px(TOOLBAR_GAP)) } else { d.ml(px(TOOLBAR_GAP)) })
                .border_color(jolt_ui::scrollbar::content_border(tree.read(cx).is_scrolled(), cx.theme()))
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(tree),
        );
        let content = if previews {
            let (least, greatest) = PROPORTIONS;
            let view = cx.weak_entity();
            let proportion = self.state.proportion.clamp(least, greatest);
            Splitter::new("problems-view-splitter", self.vertical, proportion, first, preview)
                .on_moved(move |proportion, cx| {
                    view.update(cx, |this, cx| {
                        this.state.proportion = proportion.clamp(least, greatest);
                        this.state.save(&this.root);
                        cx.notify();
                    })
                    .ok();
                })
                .into_any_element()
        } else {
            first.into_any_element()
        };
        div()
            .size_full()
            .on_action(cx.listener(|this, action: &PerformAction, window, cx| {
                // The preview is an editor of its own, with its own actions.
                let in_tree = this.focus_handle(cx).is_focused(window);
                if !in_tree || !this.perform(&action.id, window, cx) {
                    cx.propagate();
                }
            }))
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                // `use-shortcut-of="ShowIntentionActions"`.
                if this.focus_handle(cx).is_focused(window)
                    && ActionKeystrokes::matches("ShowIntentionActions", &event.keystroke, cx)
                    && this.show_fixes(None, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .child(content)
    }
}
