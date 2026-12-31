// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/usageView-impl/src/com/intellij/usages/impl/UsageViewImpl.java
// - platform/usageView-impl/src/com/intellij/usages/impl/UsageViewTreeCellRenderer.java
// - platform/usageView-impl/src/com/intellij/usages/impl/SearchForUsagesRunnable.java
// - platform/usageView/src/com/intellij/usageView/UsageTreeColors.java
// - platform/lang-impl/src/com/intellij/find/replaceInProject/ReplaceInProjectManager.java

//! A search's results in the Find tool window (`UsageViewImpl`): a toolbar, the tree of usages and
//! a preview of the selected ones, and for a replace the buttons that make it.

pub(crate) mod contents;
mod filters;
pub(crate) mod history;
mod language;
pub(crate) mod model;
pub(crate) mod options_dialog;
pub(crate) mod popup;
mod search;
mod settings;
pub(crate) mod snippet;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, AsyncApp, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, IntoElement, ParentElement as _,
    Pixels, Point, Render, SharedString, Styled as _, WeakEntity, Window, div, prelude::*, px,
};
use jolt_editor::{DocumentChange, Editor};
use jolt_protocol::SearchPattern;
use jolt_ui::advanced_settings::MANY_RESULTS;
use jolt_ui::button::Button;
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::current_theme::{tree, window as window_theme};
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::icons::{general, nodes};
use jolt_ui::popup_menu::{ActionGroups, ActionShortcuts, ActionTexts, MenuEntry, MenuItem};
use jolt_ui::tree::{CellPainter, CellState, Tree, TreeEvent, TreeLayout, TreeRow};
use jolt_ui::{ActionButton, ActiveTheme as _, FontMetrics, PerformAction, action_toolbar::ActionToolbar, splitter::Splitter};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::editor_area::EditorArea;
use crate::find_files::{Buffers, FileChange, FindRequest, Place, follow_change, plan_replacements, take_usages};
use crate::main_menu::control_text;
use crate::usage_preview::{Previewed, Replacement, UsagePreview};
use crate::workers;
use filters::{FILTERS, Filters};
use history::UsageHistory;
pub(crate) use language::LanguageUsages;
use model::{Group, NodeId, Target, Usage, UsageModel};
pub(crate) use search::UsageSearch;
pub(crate) use settings::ViewSettings;

/// The preview's `OnePixelSplitter(false, 0.5f, 0.1f, 0.9f)`.
const PREVIEW_PROPORTIONS: (f32, f32) = (0.1, 0.9);
/// `expandAll` runs by itself for fewer usages than this.
const EXPAND_LIMIT: usize = 10000;
/// The least time between two updates of the tree while a search runs.
const UPDATE_INTERVAL: Duration = Duration::from_millis(100);
/// `SimpleToolWindowPanel`'s `BorderLayout(1, 0)` beside a vertical toolbar.
const TOOLBAR_GAP: f32 = 1.;
/// `ButtonPanel`'s `FlowLayout(LEFT, 6, 0)`.
const BUTTONS_GAP: f32 = 6.;
/// `FontUtil.spaceAndThinSpace`.
const THIN_SPACE: &str = " \u{2009}";
/// `ActionPlaces.USAGE_VIEW_TOOLBAR` and `USAGE_VIEW_POPUP`.
const TOOLBAR: Option<&str> = Some("UsageViewToolbar");
const POPUP: &str = "UsageViewPopup";
/// The actions with shortcuts registered on the view.
const OWN_SHORTCUTS: [&str; 15] = [
    "OpenInRightSplit",
    "UsageView.Rerun",
    "UsageView.Exclude",
    "UsageView.Include",
    "UsageView.Remove",
    "UsageGrouping.Directory",
    "UsageGrouping.DirectoryStructure",
    "UsageGrouping.Module",
    "UsageGrouping.FlattenModules",
    "UsageGrouping.Scope",
    "UsageGrouping.UsageType",
    FILTERS[0],
    FILTERS[1],
    FILTERS[2],
    FILTERS[3],
];
/// `MergeSameLineUsagesAction`, which has no id of its own.
const MERGE_SAME_LINE: &str = "MergeSameLineUsages";

#[derive(Clone)]
pub(crate) enum UsageViewEvent {
    /// The first usages of a search are in.
    Found,
    /// The search ended, with this many usages found, and whether there are more in the project's
    /// configuration files (`searchIncludingProjectFileUsages`).
    Finished(usize, bool),
    /// More than the limit: go on? (`UsageLimitUtil.showTooManyUsagesWarning`), see
    /// [`UsageView::go_on`].
    TooMany,
    /// Show the search's popup again (`showSettings`).
    Settings(FindRequest),
    /// The same for a search for usages: their options.
    Options(LanguageUsages),
    /// The Group By popup, at the button.
    GroupBy(Point<Pixels>),
    ContextMenu(Point<Pixels>),
    /// Navigate to a usage: its file and place, and whether the editor takes the focus.
    Open(MachinePathBuf, usize, bool),
    OpenInRightSplit(MachinePathBuf, usize),
    /// Asks to open files in one right split.
    OpenAllInRightSplit(Vec<MachinePathBuf>),
    /// Select a folder in the Project tool window (`PsiDirectory.navigate`).
    SelectFolder(MachinePathBuf),
    Replace(Vec<FileChange>),
    /// The replacements were made and no usage is left (`close`).
    Done,
}

pub(crate) struct UsageView {
    root: MachinePathBuf,
    search: UsageSearch,
    filters: Filters,
    area: WeakEntity<EditorArea>,
    model: UsageModel,
    tree: Entity<Tree<NodeId>>,
    preview: Entity<UsagePreview>,
    settings: ViewSettings,
    job: Option<gpui::Task<()>>,
    searching: bool,
    /// The search's answer to the question about too many results.
    go_on: Option<async_channel::Sender<bool>>,
    /// The selection made here; another one is the user's (`userHasSelectedNode`).
    own_selection: Option<NodeId>,
    user_selected: bool,
    /// The view hasn't selected its first usage yet.
    opened: bool,
}

impl EventEmitter<UsageViewEvent> for UsageView {}

fn message(key: &str, args: &[&str], cx: &App) -> SharedString {
    ActionTexts::message("messages.UsageViewBundle", key, args, cx).unwrap_or_default()
}

/// What a search has found so far, as the view takes it.
struct Taken {
    view: WeakEntity<UsageView>,
    count: usize,
    /// How many results are many, how many there may be before the user is asked about them, and whether that is done.
    limit: usize,
    unasked: usize,
    asked: bool,
    cx: AsyncApp,
}

impl Taken {
    /// Has the view show what was found, and tells whether the search is to go on.
    async fn take(&mut self, mut usages: Vec<Usage>, targets: Vec<Target>) -> bool {
        let first = self.count == 0;
        self.count += targets.len();
        if !self.asked && self.count + usages.len() > self.unasked {
            self.asked = true;
            let rest = usages.split_off(self.limit.saturating_sub(self.count).min(usages.len()));
            self.count += usages.len();
            let (sender, answer) = async_channel::bounded(1);
            let shown = self.view.update(&mut self.cx, |view, cx| {
                view.add(usages, targets, first, cx);
                view.go_on = Some(sender);
                cx.emit(UsageViewEvent::TooMany);
            });
            if shown.is_err() || !answer.recv().await.unwrap_or(false) {
                return false;
            }
            self.count += rest.len();
            return self.view.update(&mut self.cx, |view, cx| view.add(rest, Vec::new(), false, cx)).is_ok();
        }
        self.count += usages.len();
        let started = std::time::Instant::now();
        if self.view.update(&mut self.cx, |view, cx| view.add(usages, targets, first, cx)).is_err() {
            return false;
        }
        // No more than half the time on updates.
        self.cx.background_executor().timer(UPDATE_INTERVAL.max(started.elapsed())).await;
        true
    }
}

impl UsageView {
    pub fn new(
        root: MachinePathBuf,
        search: UsageSearch,
        area: WeakEntity<EditorArea>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let view = cx.weak_entity();
        let layout = TreeLayout::from_theme(cx);
        let tree = cx.new(|cx| {
            let (width_view, text_view) = (view.clone(), view.clone());
            let renderer = move |row: &TreeRow<NodeId>, state: CellState, _: &mut Window, cx: &mut App| match view.upgrade() {
                Some(view) => view.read(cx).cell(row.id, state, cx),
                None => jolt_ui::tree::paint_nothing(),
            };
            let mut tree = Tree::new(layout, renderer, cx).smart_expander(true);
            tree.set_multiple_selection(true);
            // Search Everywhere shows a search without results too.
            tree.set_empty_text(Some(jolt_ui::status_text::NOTHING_TO_SHOW.into()), cx);
            tree.set_cell_width(move |row, window, cx| {
                width_view.upgrade().map_or(0., |view| view.read(cx).text_cell(row.id, 0., None, cx).preferred_width(window, cx))
            });
            tree.set_dynamic_search_text(move |id: &NodeId, cx| {
                text_view.upgrade().map(|view| view.read(cx).search_text(*id, cx)).unwrap_or_default()
            });
            tree
        });
        cx.subscribe(&tree, |this, _, event: &TreeEvent<NodeId>, cx| match event {
            TreeEvent::Activated(id) => this.open(*id, true, cx),
            TreeEvent::SelectionChanged(id) => this.selection_changed(*id, cx),
            TreeEvent::ContextMenu { position, .. } => cx.emit(UsageViewEvent::ContextMenu(*position)),
            _ => {}
        })
        .detach();
        // Enter opens a group's file, where a double click expands the group.
        crate::edit_source::on_enter(&tree, Self::has_source, |this, id, focus, cx| this.open(*id, focus, cx), cx);
        jolt_ui::tree::auto_scroll_to_source(
            &tree,
            |this: &Self, _| this.settings.auto_scroll_to_source,
            |this, id, cx| this.open(*id, false, cx),
            window,
            cx,
        );
        cx.observe_global::<ViewSettings>(|this, cx| this.settings_changed(cx)).detach();
        Self {
            model: UsageModel::new(root.clone(), search.found_text(cx), search.targets()),
            root,
            search,
            filters: Filters::load(),
            preview: cx.new(|_| UsagePreview::before_selection(area.clone())),
            area,
            tree,
            settings: ViewSettings::get(cx),
            job: None,
            searching: false,
            go_on: None,
            own_selection: None,
            user_selected: false,
            opened: true,
        }
    }

    pub fn searches_for(&self) -> &UsageSearch {
        &self.search
    }

    /// Whether the tree is scrolled away from its top.
    pub fn is_scrolled(&self, cx: &App) -> bool {
        self.tree.read(cx).is_scrolled()
    }

    pub fn is_searching(&self) -> bool {
        self.searching
    }

    /// The texts of the open files.
    fn buffers(&self, cx: &App) -> Arc<Buffers> {
        self.area.upgrade().map_or_else(|| Arc::new(Buffers::new(self.root.clone())), |area| area.read(cx).buffers(cx))
    }

    /// `MergeSameLineUsagesAction`'s setting, which a replace has no use for
    /// (`setMergeDupLinesAvailable`).
    fn merges(&self) -> bool {
        !self.search.replaces() && self.settings.filter_duplicated_line
    }

    /// Runs the search (`SearchForUsagesRunnable`), or runs it again (`refreshUsages`): what shows
    /// stays until something is found.
    pub fn search(&mut self, cx: &mut Context<Self>) {
        self.searching = true;
        cx.notify();
        let (search, buffers) = (self.search.clone(), self.buffers(cx));
        let asks = search.find().is_none_or(|request| request.asks);
        // Search Everywhere asks once the limit is reached, the others once it is passed.
        let limit = MANY_RESULTS.most();
        let unasked = limit - usize::from(matches!(search, UsageSearch::Everywhere(_)));
        let places = if let UsageSearch::Language(usages) = &search { Some((usages.ask(cx), usages.scope.clone())) } else { None };
        let root = self.root.clone();
        let open = self.area.upgrade().map(|area| area.read(cx).open_text_files(cx)).unwrap_or_default();
        self.job = Some(cx.spawn(async move |this, cx| {
            let mut taken = Taken { view: this.clone(), count: 0, limit, unasked, asked: !asks, cx: cx.clone() };
            // It looks for no more than this while the user is asked about them.
            let first = if asks { limit + 1 } else { usize::MAX };
            let mut take = async |usages| taken.take(usages, Vec::new()).await;
            let skipped = match search {
                UsageSearch::Find(request) => request.run(&open, &buffers, first, &mut take, cx).await,
                UsageSearch::Everywhere(results) => {
                    results.run(&open, &buffers, first, async |usages, targets| taken.take(usages, targets).await, cx).await;
                    false
                }
                UsageSearch::Language(_) => {
                    if let Some((places, scope)) = places {
                        let places = places.await;
                        let found = cx.update(|cx| scope.usages_at(places, &root, &buffers, cx));
                        take_usages(found, &mut take).await;
                    }
                    false
                }
            };
            let count = taken.count;
            this.update(cx, |this, cx| this.search_finished(count, skipped, cx)).ok();
        }));
    }

    /// The user's answer about too many results: whether to go on.
    pub fn go_on(&mut self, go_on: bool) {
        if let Some(sender) = self.go_on.take() {
            sender.try_send(go_on).ok();
        }
    }

    /// `ProgressIndicator.cancel`, as the view closes.
    pub fn cancel(&mut self) {
        self.job = None;
        self.searching = false;
    }

    /// What was found since the last time; the `first` ones take the place of an earlier search's.
    fn add(&mut self, usages: Vec<Usage>, targets: Vec<Target>, first: bool, cx: &mut Context<Self>) {
        if first {
            self.model = UsageModel::new(self.root.clone(), self.search.found_text(cx), self.search.targets());
            self.user_selected = false;
            self.own_selection = None;
            self.tree.update(cx, |tree, cx| {
                tree.set_expanded_set(HashSet::new(), cx);
                tree.select(None, cx);
            });
        }
        self.model.add(usages);
        self.model.add_targets(targets);
        self.rebuild(cx);
        if first {
            self.expand_after_reset(cx);
            cx.emit(UsageViewEvent::Found);
        }
    }

    /// `searchFinished`: the first usage selected unless the user has selected another node.
    fn search_finished(&mut self, count: usize, skipped: bool, cx: &mut Context<Self>) {
        self.searching = false;
        self.job = None;
        if count > 0 {
            if self.settings.expanded && count < EXPAND_LIMIT {
                self.expand_all(cx);
            }
            if self.user_selected {
            } else if self.model.is_empty() {
                // The tree's first node, which nothing takes the selection from.
                self.own_selection = Some(NodeId::Targets);
                self.tree.update(cx, |tree, cx| tree.select(Some(NodeId::Targets), cx));
            } else if let Some(row) = self.model.first_row() {
                self.select_node(NodeId::Usage(row), cx);
                // A view that has just opened had nothing visible yet.
                if std::mem::take(&mut self.opened) {
                    self.tree.update(cx, |tree, cx| tree.select_path_centered(NodeId::Usage(row), cx));
                }
            }
        }
        cx.emit(UsageViewEvent::Finished(count, skipped));
        cx.notify();
    }

    /// `expandTreeAfterReset`: the targets and the groups on the first level.
    fn expand_after_reset(&mut self, cx: &mut Context<Self>) {
        let roots: Vec<_> = self.model.roots().into_iter().map(|node| node.id).collect();
        self.tree.update(cx, |tree, cx| tree.expand_all_of(roots, cx));
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.model.rebuild(&self.settings, self.merges());
        let roots = self.model.roots();
        self.tree.update(cx, |tree, cx| tree.set_roots(roots, cx));
        cx.notify();
    }

    /// Makes the tree again with the usages that showed still showing and the selected ones
    /// selected (`rulesChanged`, `captureUsagesExpandState`, `restoreUsageExpandState`).
    fn rebuild_keeping_state(&mut self, cx: &mut Context<Self>) {
        let expanded = self.tree.read(cx).expanded().clone();
        let shown = self.model.all_rows().into_iter();
        let shown = shown.filter(|row| self.model.ancestors(NodeId::Usage(*row)).iter().all(|group| expanded.contains(group)));
        let shown: HashSet<usize> = shown.flat_map(|row| self.model.row(row).iter().map(|usage| usage.id)).collect();
        let selection = self.tree.read(cx).selection().into_iter().copied().collect::<Vec<_>>();
        let rows = selection.iter().filter_map(|node| if let NodeId::Usage(row) = node { Some(*row) } else { None });
        let selected: HashSet<usize> = rows.flat_map(|row| self.model.row(row).iter().map(|usage| usage.id)).collect();
        self.rebuild(cx);
        let model = &self.model;
        let has = |row: &usize, ids: &HashSet<usize>| model.row(*row).iter().any(|usage| ids.contains(&usage.id));
        let rows = model.all_rows();
        let expand: HashSet<NodeId> =
            rows.iter().filter(|row| has(row, &shown)).flat_map(|row| model.ancestors(NodeId::Usage(*row))).collect();
        let mut select: Vec<NodeId> = rows.iter().filter(|row| has(row, &selected)).map(|row| NodeId::Usage(*row)).collect();
        if select.is_empty() {
            select = selection.into_iter().filter(|node| !matches!(node, NodeId::Usage(_)) && self.exists(*node)).collect();
        }
        self.own_selection = select.last().copied();
        self.expand_after_reset(cx);
        self.tree.update(cx, |tree, cx| {
            tree.expand_all_of(expand, cx);
            tree.select_many(select, cx);
        });
    }

    fn exists(&self, node: NodeId) -> bool {
        match node {
            NodeId::Group(id) => self.model.group(id).is_some(),
            NodeId::Usage(id) => !self.model.row(id).is_empty(),
            _ => true,
        }
    }

    fn settings_changed(&mut self, cx: &mut Context<Self>) {
        let before = std::mem::replace(&mut self.settings, ViewSettings::get(cx));
        // What the tree's shape doesn't depend on.
        let shape = |settings: &ViewSettings| ViewSettings {
            expanded: false,
            auto_scroll_to_source: false,
            preview_usages: false,
            replace_preview_usages: false,
            preview_usages_splitter_proportions: 0.,
            ..settings.clone()
        };
        if shape(&before) != shape(&self.settings) {
            self.rebuild_keeping_state(cx);
        }
        cx.notify();
    }

    fn select_node(&mut self, node: NodeId, cx: &mut Context<Self>) {
        self.own_selection = Some(node);
        let ancestors = self.model.ancestors(node);
        self.tree.update(cx, |tree, cx| {
            tree.expand_all_of(ancestors, cx);
            tree.select_path(node, cx);
        });
    }

    fn selection_changed(&mut self, lead: Option<NodeId>, cx: &mut Context<Self>) {
        let own = lead == self.own_selection;
        if lead.is_some() && !own {
            self.user_selected = true;
        }
        self.own_selection = None;
        // The targets' node selected at first isn't the user's choice: nothing is previewed yet.
        if !(own && lead == Some(NodeId::Targets)) {
            self.update_preview(cx);
        }
        cx.notify();
    }

    /// `getSelectedNodes`.
    fn selection(&self, cx: &App) -> Vec<NodeId> {
        self.tree.read(cx).selection().into_iter().copied().collect()
    }

    /// The rows selected, with those under selected groups.
    fn selected_rows(&self, cx: &App) -> Vec<usize> {
        self.model.rows_under(self.selection(cx))
    }

    fn shows_preview(&self) -> bool {
        if self.search.replaces() { self.settings.replace_preview_usages } else { self.settings.preview_usages }
    }

    fn update_preview(&mut self, cx: &mut Context<Self>) {
        // `USAGE_INFO_LIST_KEY`: the lead's usages, of which a group has none.
        let lead = self.lead(cx).and_then(|node| if let NodeId::Usage(row) = node { Some(row) } else { None });
        let usages = lead.iter().flat_map(|row| self.model.row(*row));
        let previewed = Previewed::new(usages.map(|usage| (usage.path.clone(), (usage.range.start, usage.range.end))));
        let buffers = self.buffers(cx);
        // `setupViewPresentation`: what the selected usage becomes, for a regular expression.
        let replacement = self.search.find().filter(|request| request.replace).and_then(|request| {
            let search = request.search().filter(|search| search.options().regex)?;
            Some(Replacement { search: search.clone(), text: request.replacement().to_owned() })
        });
        self.preview.update(cx, |preview, cx| {
            preview.set_replacement(replacement, cx);
            preview.show(previewed, buffers, cx);
        });
    }

    fn open(&mut self, node: NodeId, focus: bool, cx: &mut Context<Self>) {
        if let Some(folder) = self.target(node).filter(|target| target.folder) {
            cx.emit(UsageViewEvent::SelectFolder((*folder.path).clone()));
        } else if let Some((path, offset)) = self.place(node) {
            cx.emit(UsageViewEvent::Open(path, offset, focus));
        }
    }

    /// `Navigatable.canNavigateToSource`.
    fn has_source(&self, node: &NodeId, _: &App) -> bool {
        self.place(*node).is_some() && !self.target(*node).is_some_and(|target| target.folder)
    }

    fn target(&self, node: NodeId) -> Option<&Target> {
        if let NodeId::Target(index) = node { self.model.targets().get(index) } else { None }
    }

    /// The files of the selected nodes and those under them, the lead's first
    /// (`CommonDataKeys.VIRTUAL_FILE_ARRAY`).
    fn selected_files(&self, cx: &App) -> Vec<Arc<MachinePathBuf>> {
        let targets = self.selection(cx).into_iter().filter_map(|node| self.target(node)).filter(|target| !target.folder);
        let targets = targets.map(|target| target.path.clone());
        let usages = self.selected_rows(cx).into_iter().filter_map(|row| Some(self.model.row(row).first()?.path.clone()));
        let mut seen = HashSet::new();
        targets.chain(usages).filter(|path| seen.insert(path.clone())).collect()
    }

    /// What a node navigates to (`Node`'s navigatable): a usage's place, or a file's start or a target.
    fn place(&self, node: NodeId) -> Option<(MachinePathBuf, usize)> {
        match node {
            NodeId::Usage(id) => self.model.row(id).first().map(|usage| ((*usage.path).clone(), usage.range.start)),
            NodeId::Group(id) => match &self.model.group(id)?.group {
                Group::File(path) => Some(((**path).clone(), 0)),
                _ => None,
            },
            NodeId::Target(_) => self.target(node).map(|target| ((*target.path).clone(), target.offset)),
            NodeId::Targets => None,
        }
    }

    fn lead(&self, cx: &App) -> Option<NodeId> {
        self.tree.read(cx).selected().copied()
    }

    /// Next and Previous Occurrence: selects the usage and navigates to it.
    fn step(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        let Some(node) = self.model.beside(self.lead(cx), forward) else { return false };
        self.select_node(node, cx);
        self.open(node, !self.search.replaces(), cx);
        true
    }

    fn expand_all(&mut self, cx: &mut Context<Self>) {
        let groups: Vec<_> = self.model.group_ids().chain([NodeId::Targets]).collect();
        self.tree.update(cx, |tree, cx| tree.expand_all_of(groups, cx));
    }

    /// `collapseAll(3)` with `TreeUtil.collapseAll`: only what is above the selection's ancestor on
    /// the third level, the invisible root's being the first, stays open, and that is selected.
    fn collapse_all(&mut self, cx: &mut Context<Self>) {
        let kept = self.lead(cx).map(|lead| {
            let mut path = self.model.ancestors(lead);
            path.insert(0, lead);
            path.reverse();
            path.truncate(2);
            path
        });
        self.tree.update(cx, |tree, cx| {
            let mut expanded = HashSet::from([NodeId::Targets]);
            if let Some(path) = &kept {
                expanded.extend(path[..path.len() - 1].iter().copied());
            }
            tree.set_expanded_set(expanded, cx);
            tree.select(kept.and_then(|path| path.last().copied()), cx);
            tree.reveal_selection(false);
        });
    }

    /// `ExcludeActionHandler`: then the next usage is selected.
    fn exclude(&mut self, excluded: bool, cx: &mut Context<Self>) {
        let rows = self.selected_rows(cx);
        self.model.set_excluded(&rows, excluded);
        let after = rows.last().map(|row| NodeId::Usage(*row));
        if excluded && let Some(next) = self.model.beside(after, true) {
            self.select_node(next, cx);
        }
        self.tree.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    /// `RemoveUsageAction` (`removeUsagesBulk`): the usages go, and the next one is selected.
    fn remove_rows(&mut self, rows: &[usize], cx: &mut Context<Self>) {
        let all = self.model.all_rows();
        let removed: HashSet<usize> = rows.iter().copied().collect();
        // `getNodeToSelect`: the next usage that stays, or the one before.
        let at = rows.last().and_then(|row| all.iter().position(|other| other == row)).unwrap_or(0);
        let next = all[at.min(all.len())..].iter().chain(all[..at.min(all.len())].iter().rev()).find(|row| !removed.contains(row)).copied();
        let ids = rows.iter().flat_map(|row| self.model.row(*row).iter().map(|usage| usage.id)).collect();
        self.model.remove(&ids);
        self.rebuild(cx);
        match next {
            Some(next) => self.select_node(NodeId::Usage(next), cx),
            None => self.tree.update(cx, |tree, cx| tree.select(None, cx)),
        }
    }

    /// The document of `path` changed: the usages in it follow.
    pub fn document_changed(&mut self, path: &MachinePath, source: &Entity<Editor>, change: &DocumentChange, cx: &mut Context<Self>) {
        if let Some(offset) = self.search.document_changed(path, change) {
            self.model.move_target(offset);
        }
        if self.model.usages().iter().any(|usage| usage.path.as_path() == path) {
            let document = source.read(cx).document().clone();
            self.model.update_file(path, |usages| follow_change(usages, &document, change));
            self.rebuild(cx);
        }
        self.preview.update(cx, |preview, cx| preview.document_changed(path, source, change, cx));
    }

    /// The usages of `rows` replaced (`replaceUsages`): those with a malformed replacement are
    /// excluded and stay; the view closes once none is left.
    pub fn replace(&mut self, rows: &[usize], cx: &mut Context<Self>) {
        let Some(request) = self.search.find().cloned() else { return };
        let Some(search) = request.search() else { return };
        let rows = rows.iter().copied().filter(|row| !self.model.is_excluded(NodeId::Usage(*row)));
        let mut usages: Vec<Usage> = rows.filter_map(|row| self.model.row(row).first().cloned()).collect();
        usages.sort_by(|a, b| a.path.cmp(&b.path).then(a.range.start.cmp(&b.range.start)));
        let places: Vec<_> =
            usages.iter().map(|usage| Place { path: usage.path.clone(), range: usage.range.clone(), stamp: None }).collect();
        let pattern = SearchPattern { text: request.query().to_owned(), options: search.options() };
        let planned = plan_replacements(&places, &self.buffers(cx), pattern, request.replacement().to_owned(), cx);
        workers::detach(workers::then(planned, self, cx, move |this, planned, cx| {
            let Some(planned) = planned else { return };
            let machine = this.root.machine();
            // The rows may be others by now.
            let malformed: HashSet<usize> =
                planned.malformed.iter().filter_map(|malformed| Some(usages.get(malformed.place)?.id)).collect();
            let asked: HashSet<usize> = usages.iter().map(|usage| usage.id).collect();
            let rows = this.model.all_rows().into_iter();
            let rows = rows.filter(|row| this.model.row(*row).first().is_some_and(|usage| asked.contains(&usage.id)));
            let is_malformed = |row: &usize| this.model.row(*row).first().is_some_and(|usage| malformed.contains(&usage.id));
            let (malformed, replaced): (Vec<_>, Vec<_>) = rows.partition(is_malformed);
            this.model.set_excluded(&malformed, true);
            this.remove_rows(&replaced, cx);
            cx.emit(UsageViewEvent::Replace(planned.files.into_iter().map(|file| FileChange::of(&machine, file)).collect()));
            if this.model.is_empty() {
                cx.emit(UsageViewEvent::Done);
            }
        }));
    }

    /// Replace All: with usages in more than one file the user is asked first
    /// (`showReplaceAllConfirmDialog`).
    fn replace_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.model.all_rows();
        let rows: Vec<usize> = rows.into_iter().filter(|row| !self.model.is_excluded(NodeId::Usage(*row))).collect();
        if rows.is_empty() || self.searching {
            return;
        }
        let files: HashSet<_> = rows.iter().filter_map(|row| Some(self.model.row(*row).first()?.path.clone())).collect();
        if files.len() < 2 {
            self.replace(&rows, cx);
            return;
        }
        let Some(request) = self.search.find() else { return };
        let this = cx.weak_entity();
        let (find, with) = (request.query(), request.replacement());
        crate::find_files::confirm_replace_all(&rows.len().to_string(), find, &files.len().to_string(), with, window, cx, move |cx| {
            this.update(cx, |this, cx| this.replace(&rows, cx)).ok();
        });
    }

    /// The shortcuts registered on the view (`registerCustomShortcutSet`, `addButtonToLowerPane`),
    /// which go before the editor's actions on the same keys.
    fn own_shortcut(&mut self, stroke: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let modifiers = stroke.modifiers;
        let only = |modifier: bool| modifier && modifiers.number_of_modifiers() == 1;
        if self.search.replaces() && stroke.key == "enter" && modifiers.alt && !modifiers.control && !modifiers.platform {
            return self.perform(if modifiers.shift { "replace-all" } else { "replace-selected" }, window, cx);
        }
        // The preview's editor has its own.
        if !self.tree.focus_handle(cx).is_focused(window) {
            return false;
        }
        if only(modifiers.control) && stroke.key == "l" {
            return self.perform(MERGE_SAME_LINE, window, cx);
        }
        let found = OWN_SHORTCUTS.iter().find(|id| jolt_ui::popup_menu::ActionKeystrokes::matches(id, stroke, cx));
        found.is_some_and(|id| self.perform(id, window, cx))
    }

    /// Runs one of the view's actions; false for another's.
    pub fn perform(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let toggle = |cx: &mut Context<Self>, change: fn(&mut ViewSettings)| ViewSettings::update(cx, change);
        match id {
            "UsageView.Rerun" | "Rerun" if self.search.can_run_again(cx) => self.search(cx),
            "NextOccurence" => return self.step(true, cx),
            "PreviousOccurence" => return self.step(false, cx),
            "UsageView.Exclude" | "$Delete" => self.exclude(true, cx),
            "UsageView.Include" => self.exclude(false, cx),
            "UsageView.Remove" | "$Cut" => {
                let rows = self.selected_rows(cx);
                if rows.is_empty() {
                    return false;
                }
                self.remove_rows(&rows, cx);
            }
            "$Copy" => {
                let texts: Vec<_> = self.selection(cx).into_iter().map(|node| self.copied_text(node, cx)).collect();
                if texts.is_empty() {
                    return false;
                }
                jolt_ui::clipboard::write(texts.join("\n"), cx);
            }
            "EditSource" => match self.lead(cx) {
                Some(node) if self.place(node).is_some() => self.open(node, true, cx),
                _ => return false,
            },
            "OpenInRightSplit" => {
                let lead = self.lead(cx).and_then(|node| self.place(node));
                let files = self.selected_files(cx);
                match lead {
                    _ if files.is_empty() => return false,
                    Some((path, offset)) => cx.emit(UsageViewEvent::OpenInRightSplit(path, offset)),
                    None => cx.emit(UsageViewEvent::OpenAllInRightSplit(files.iter().map(|path| (**path).clone()).collect())),
                }
            }
            "ExpandAll" => {
                self.expand_all(cx);
                toggle(cx, |settings| settings.expanded = true);
            }
            "CollapseAll" => {
                self.collapse_all(cx);
                toggle(cx, |settings| settings.expanded = false);
            }
            "UsageGrouping.UsageType" => toggle(cx, |settings| settings.usage_type = !settings.usage_type),
            "UsageGrouping.Module" => toggle(cx, |settings| settings.module = !settings.module),
            "UsageGrouping.FlattenModules" if self.settings.module => {
                toggle(cx, |settings| settings.flatten_modules = !settings.flatten_modules)
            }
            "UsageGrouping.Scope" => toggle(cx, |settings| settings.scope = !settings.scope),
            // `GroupByDirectoryAction` and `GroupByDirectoryStructureAction` turn each other off.
            "UsageGrouping.Directory" => toggle(cx, |settings| {
                settings.package = !settings.package;
                settings.directory_structure &= !settings.package;
            }),
            "UsageGrouping.DirectoryStructure" => toggle(cx, |settings| {
                settings.directory_structure = !settings.directory_structure;
                settings.package &= !settings.directory_structure;
            }),
            filter if FILTERS.contains(&filter) && self.search.find().is_none() => {
                self.filters.toggle(filter);
                cx.notify();
            }
            MERGE_SAME_LINE if !self.search.replaces() => {
                toggle(cx, |settings| settings.filter_duplicated_line = !settings.filter_duplicated_line)
            }
            "ReplaceInPath" | "FindInPath" => match self.search.find() {
                Some(request) if request.replace == (id == "ReplaceInPath") => cx.emit(UsageViewEvent::Settings(request.clone())),
                _ => return false,
            },
            "ShowSettingsAndFindUsages" => match &self.search {
                UsageSearch::Language(usages) if usages.has_options() => cx.emit(UsageViewEvent::Options(usages.clone())),
                _ => return false,
            },
            "preview" => {
                let replace = self.search.replaces();
                ViewSettings::update(cx, |settings| {
                    let setting = if replace { &mut settings.replace_preview_usages } else { &mut settings.preview_usages };
                    *setting = !*setting;
                });
                self.update_preview(cx);
            }
            "replace-all" if self.search.replaces() => self.replace_all(window, cx),
            "replace-selected" if self.search.replaces() && !self.searching => {
                let rows = self.selected_rows(cx);
                self.replace(&rows, cx);
            }
            _ => return false,
        }
        true
    }

    /// The Group By popup's entries: the grouping actions by name, Flatten Modules after Module
    /// (`UsageGroupingRulesDefaultRanks`' actions sorted by text), then the merging of lines.
    pub fn group_by_entries(&self, cx: &App) -> Vec<jolt_ui::list_popup::ListEntry> {
        use jolt_ui::list_popup::{ListEntry, ListItem};
        let settings = &self.settings;
        let text = |key: &str| message(key, &[], cx);
        let item = |id: &str, text: SharedString, on: bool| {
            let mut item = ListItem::new(id.to_owned(), text);
            item.shortcut = ActionShortcuts::text(id, cx);
            item.toggle(on)
        };
        let mut flatten = item("UsageGrouping.FlattenModules", text("action.flatten.modules"), settings.flatten_modules);
        flatten.set_enabled(settings.module);
        // IdeBundle `action.title.group.by.directory`.
        let directory = ActionTexts::message("messages.IdeBundle", "action.title.group.by.directory", &[], cx).unwrap_or_default();
        let mut entries = vec![
            ListEntry::Header(text("action.group.by.title")),
            ListEntry::Item(item("UsageGrouping.Directory", directory, settings.package)),
            ListEntry::Item(item(
                "UsageGrouping.DirectoryStructure",
                text("action.group.by.directory.structure"),
                settings.directory_structure,
            )),
            // Without a file's structure (language servers give it) the action changes nothing.
            ListEntry::Item(
                item("UsageGrouping.FileStructure", text("action.group.by.file.structure"), settings.file_structure).unported(),
            ),
            ListEntry::Item(item("UsageGrouping.Module", text("action.group.by.module"), settings.module)),
            ListEntry::Item(flatten),
            ListEntry::Item(item("UsageGrouping.Scope", text("action.group.by.test.production"), settings.scope)),
            ListEntry::Item(item("UsageGrouping.UsageType", text("action.group.by.usage.type"), settings.usage_type)),
        ];
        if !self.search.replaces() {
            entries.push(ListEntry::Separator);
            let mut merge = item(MERGE_SAME_LINE, text("action.merge.same.line"), settings.filter_duplicated_line);
            // The action's own shortcut, Control+L.
            merge.shortcut = Some(jolt_ui::keymap_text::shortcut_text(&[(true, false, false, false, "l")]).into());
            entries.push(ListEntry::Item(merge));
        }
        entries
    }

    /// Where the tree is seen, in window coordinates.
    pub fn tree_bounds(&self, cx: &App) -> gpui::Bounds<Pixels> {
        self.tree.read(cx).viewport()
    }

    /// Where a popup for the selection shows.
    pub fn popup_location(&self, cx: &App) -> Option<Point<Pixels>> {
        self.tree.read(cx).popup_location()
    }

    /// The tree's popup menu (`UsageView.Popup`).
    pub fn menu_entries(&self, history: &UsageHistory, cx: &App) -> Vec<MenuEntry> {
        let selection = self.selection(cx);
        let rows = self.selected_rows(cx);
        let any = |excluded: bool| rows.iter().any(|row| self.model.is_excluded(NodeId::Usage(*row)) == excluded);
        let navigates = self.lead(cx).is_some_and(|node| self.place(node).is_some());
        let files = !self.selected_files(cx).is_empty();
        jolt_ui::popup_menu::present(ActionGroups::entries_at("UsageView.Popup", POPUP, cx), &|item: &mut MenuItem| {
            match item.id.as_ref() {
                "UsageView.Rerun" => {
                    item.set_enabled(true);
                    return self.search.can_run_again(cx);
                }
                "EditSource" => {
                    item.set_enabled(navigates);
                    return navigates;
                }
                "OpenInRightSplit" => {
                    item.set_enabled(files);
                    return files;
                }
                "UsageView.Exclude" => {
                    item.set_enabled(any(false));
                    return any(false);
                }
                "UsageView.Include" => {
                    item.set_enabled(any(true));
                    return any(true);
                }
                "UsageView.Remove" => item.set_enabled(!rows.is_empty() && !selection.is_empty()),
                history::VIEW_ACTION => item.set_enabled(history.newest_first(cx).nth(1).is_some()),
                "ExportToTextFile" => {}
                _ => return false,
            }
            true
        })
    }

    /// `forced`: a focused selected row's color in the themes that have one
    /// (`ColoredTreeCellRenderer.append`).
    fn text_cell(&self, id: NodeId, row_height: f32, forced: Option<gpui::Hsla>, cx: &App) -> ColoredCell {
        let theme = cx.theme();
        let foreground = tree::foreground(theme);
        // `NamedColorUtil.getInactiveTextColor`.
        let grey = window_theme::info_foreground(theme);
        let cell = ColoredCell::new(row_height);
        let excluded = self.model.is_excluded(id);
        match id {
            NodeId::Targets => cell.append(Fragment::bold(self.targets_text(cx), foreground)),
            NodeId::Target(_) => match self.target(id) {
                Some(target) => {
                    let location = target.location.iter().map(|location| Fragment::new(format!(" {location}"), grey));
                    cell.icon(target.icon).append(Fragment::new(target.name.clone(), foreground)).append_all(location)
                }
                None => cell.icon("expui/general/search.svg").append(Fragment::new(self.target_text(id, cx), foreground)),
            },
            NodeId::Group(id) => {
                let Some(node) = self.model.group(id) else { return cell };
                // The groups right under the root are bold (`GroupNode`'s `REGULAR_BOLD`).
                let weight = if node.parent.is_none() { FontWeight::SEMIBOLD } else { FontWeight::NORMAL };
                let (cell, color) = match &node.group {
                    Group::Module => (cell.icon(nodes::MODULE), foreground),
                    Group::Directory(_) => (cell.icon(nodes::FOLDER), foreground),
                    Group::File(path) => {
                        let color = crate::file_statuses::FileStatuses::color(path, cx).unwrap_or(foreground);
                        (cell.icon(crate::project_view::file_icon_for(path)), color)
                    }
                    _ => (cell, foreground),
                };
                let count = message("usage.view.counter", &[&node.count.to_string()], cx);
                cell.append(Fragment::new(format!("{} ", node.text), color).weight(weight).strikeout(excluded))
                    .append(Fragment::new(format!("{THIN_SPACE}{count}"), grey).weight(weight).strikeout(excluded))
            }
            NodeId::Usage(id) => {
                let row = self.model.row(id);
                let Some(usage) = row.first() else { return cell };
                let snippet = usage.merged_snippet.as_ref().filter(|_| row.len() > 1).unwrap_or(&usage.snippet);
                let cell = if usage.file_icon { cell.icon(crate::project_view::file_icon_for(&usage.path)) } else { cell };
                let line = Fragment::new(format!("{} ", usage.line + 1), grey).strikeout(excluded);
                cell.append(line).append_all(snippet::fragments(snippet, forced, cx).map(|(fragment, matched)| {
                    fragment.weight(if matched { FontWeight::SEMIBOLD } else { FontWeight::NORMAL }).strikeout(excluded)
                }))
            }
        }
    }

    fn cell(&self, id: NodeId, state: CellState, cx: &App) -> CellPainter {
        let forced = (state.selected && state.focused).then(|| tree::forced_selection_foreground(cx.theme())).flatten();
        let cell = self.text_cell(id, state.row_height, forced, cx);
        // `SpeedSearchUtil.applySpeedSearchHighlighting`, in all the text.
        jolt_ui::tree::paint_element(jolt_ui::speed_search::highlight(cell, usize::MAX, state.speed_search.as_deref()))
    }

    /// `MyTree`'s speed search text: a node's text, a group's with its count.
    fn search_text(&self, id: NodeId, cx: &App) -> String {
        match id {
            NodeId::Group(group) => self.model.group(group).map(|node| format!("{} ({})", node.text, node.count)).unwrap_or_default(),
            _ => self.copied_text(id, cx),
        }
    }

    /// A node's text as copying takes it (`Node.getNodeText`).
    fn copied_text(&self, id: NodeId, cx: &App) -> String {
        match id {
            NodeId::Targets => self.targets_text(cx),
            NodeId::Target(_) => self.target_text(id, cx),
            NodeId::Group(id) => self.model.group(id).map(|node| node.text.clone()).unwrap_or_default(),
            NodeId::Usage(_) => self.text_cell(id, 0., None, cx).main_text(usize::MAX),
        }
    }

    /// `UsageViewPresentation.getTargetsNodeText`.
    fn targets_text(&self, cx: &App) -> String {
        match &self.search {
            UsageSearch::Find(_) | UsageSearch::Language(_) => message("node.targets", &[], cx).to_string(),
            UsageSearch::Everywhere(_) => {
                ActionTexts::message("messages.IdeBundle", "searcheverywhere.found.targets.title", &[], cx).unwrap_or_default().to_string()
            }
        }
    }

    /// A target's name, or what was searched for.
    fn target_text(&self, id: NodeId, cx: &App) -> String {
        match (self.target(id), self.search.find()) {
            (Some(target), _) => target.name.clone(),
            (None, Some(request)) => request.target_text(cx),
            (None, None) => String::new(),
        }
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let action = |id: &'static str| {
            let this = this.clone();
            move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| this.perform(id, window, cx)).ok();
            }
        };
        let find = self.search.find();
        // `ConfigurableUsageTarget.getShortcut`: a file's or folder's settings are those of Find Usages.
        let settings_action = match find {
            Some(request) if request.replace => "ReplaceInPath",
            Some(_) => "FindInPath",
            None => "ShowSettingsAndFindUsages",
        };
        let lead = self.lead(cx);
        let popup = this.clone();
        let theme = cx.theme();
        let pressed = theme.color_or("ActionButton.pressedBackground", 0x4E5157);
        let mut toolbar = ActionToolbar::new("usage-view-toolbar").vertical();
        if self.search.can_run_again(cx) {
            toolbar = toolbar.button(
                ActionButton::new("usages-rerun", "expui/general/refresh.svg")
                    .action("UsageView.Rerun", TOOLBAR)
                    .on_click(action("UsageView.Rerun")),
            );
        }
        toolbar = toolbar
            .button(
                ActionButton::new("usages-previous", "expui/general/up.svg")
                    .action("PreviousOccurence", TOOLBAR)
                    .disabled(self.model.beside(lead, false).is_none())
                    .on_click(action("PreviousOccurence")),
            )
            .button(
                ActionButton::new("usages-next", "expui/general/down.svg")
                    .action("NextOccurence", TOOLBAR)
                    .disabled(self.model.beside(lead, true).is_none())
                    .on_click(action("NextOccurence")),
            )
            .separator();
        // `canShowSettings`: while there is a target.
        if find.is_some() || !self.model.targets().is_empty() {
            let settings = ActionButton::new("usages-settings", "expui/general/settings.svg")
                // `ActionButton.updateToolTipText`: no description, not being a
                // `TooltipDescriptionProvider`.
                .help(
                    HelpTooltip::new(message("action.text.usage.view.settings", &[], cx))
                        .shortcut(ActionShortcuts::text(settings_action, cx)),
                );
            // Those of Search Everywhere's results are about a file or folder, whose usages Jolt doesn't find.
            let has_options = match &self.search {
                UsageSearch::Find(_) => true,
                UsageSearch::Everywhere(_) => false,
                UsageSearch::Language(usages) => usages.has_options(),
            };
            let settings = if has_options { settings.on_click(action(settings_action)) } else { settings.unported() };
            toolbar = toolbar.button(settings).separator();
        }
        toolbar = toolbar.button(
            ActionButton::new("usages-group-by", "expui/general/show.svg")
                .help(HelpTooltip::new(message("action.group.by.title", &[], cx)))
                .dropdown(true)
                .on_click_bounds(move |bounds, _, cx| {
                    // `ActionButton.showActionGroupPopup`, under a vertical toolbar's button
                    // too (`showUnderneathOf`: 2 in from its left).
                    let position = gpui::point(bounds.left() + px(2.), bounds.bottom());
                    popup.update(cx, |_, cx| cx.emit(UsageViewEvent::GroupBy(position))).ok();
                }),
        );
        // `addFilteringFromExtensionPoints`: for code usages, which a text search's are not.
        if find.is_none() {
            for (id, (icon, size)) in FILTERS.into_iter().zip(filters::ICONS) {
                let icon = jolt_icons::action_icon(icon).unwrap_or_default();
                toolbar = toolbar.button(
                    ActionButton::new(id, icon)
                        .icon_size(px(size))
                        .action(id, TOOLBAR)
                        .selected(self.filters.shows(id), pressed, None)
                        .on_click(action(id)),
                );
            }
        }
        toolbar
            .button(ActionButton::new("usages-expand", general::EXPAND_ALL).action("ExpandAll", TOOLBAR).on_click(action("ExpandAll")))
            .button(
                ActionButton::new("usages-collapse", general::COLLAPSE_ALL).action("CollapseAll", TOOLBAR).on_click(action("CollapseAll")),
            )
            .separator()
            .button(
                ActionButton::new("usages-preview", "expui/general/previewVertically.svg")
                    .help(HelpTooltip::new(message("preview.usages.action.text", &[], cx)))
                    .selected(self.shows_preview(), pressed, None)
                    .on_click(action("preview")),
            )
    }

    /// `ButtonPanel` with a replace's buttons (`addReplaceActions`), under a line.
    fn buttons(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let small = (theme.ui_font_size - px(2.)).max(px(11.));
        let metrics = FontMetrics::new(&theme.ui_font_family, small, FontWeight::NORMAL, cx);
        let hint = jolt_ui::keymap_text::shortcut_text(&[(false, true, false, false, "enter")]);
        // The usages to replace are the selected ones that aren't excluded; Replace All asks for any
        // usage at all.
        let selected = self.selected_rows(cx).into_iter().filter(|row| !self.model.is_excluded(NodeId::Usage(*row))).count();
        let all_text = control_text("messages.FindBundle", "find.replace.all.action", &[], cx);
        let selected_text = control_text("messages.FindBundle", "find.replace.selected.action", &[&selected.to_string()], cx);
        div()
            .flex_none()
            .w_full()
            .border_t_1()
            .border_color(theme.color_or("Borders.color", 0x26282C))
            .flex()
            .items_center()
            .gap(px(BUTTONS_GAP))
            .pl(px(BUTTONS_GAP))
            .child(
                Button::new("usages-replace-all", all_text)
                    .enabled(!self.searching && !self.model.is_empty())
                    .on_click(cx.listener(|this, _, window, cx| this.replace_all(window, cx))),
            )
            .child(Button::new("usages-replace-selected", selected_text).enabled(!self.searching && selected > 0).on_click(cx.listener(
                |this, _, window, cx| {
                    this.perform("replace-selected", window, cx);
                },
            )))
            .child(
                div()
                    .ml(px(-1.))
                    .text_size(small)
                    .line_height(metrics.line_height())
                    .text_color(window_theme::disabled_foreground(theme))
                    .child(hint),
            )
    }
}

impl Focusable for UsageView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.tree.focus_handle(cx)
    }
}

impl Render for UsageView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = if self.shows_preview() {
            let (least, greatest) = PREVIEW_PROPORTIONS;
            let proportion = self.settings.preview_usages_splitter_proportions.clamp(least, greatest);
            Splitter::new("usage-view-splitter", false, proportion, self.tree.clone(), self.preview.clone())
                .on_moved(move |proportion, cx| {
                    ViewSettings::update(cx, |settings| {
                        settings.preview_usages_splitter_proportions = proportion.clamp(least, greatest);
                    });
                })
                .into_any_element()
        } else {
            self.tree.clone().into_any_element()
        };
        div()
            .size_full()
            .flex()
            .on_action(cx.listener(|this, action: &PerformAction, window, cx| {
                // The preview is an editor of its own, with its own actions.
                let in_tree = this.tree.focus_handle(cx).is_focused(window);
                let own =
                    in_tree || !matches!(action.id.as_ref(), "$Delete" | "$Cut" | "$Copy" | "EditSource" | "ExpandAll" | "CollapseAll");
                if !own || !this.perform(&action.id, window, cx) {
                    cx.propagate();
                }
            }))
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if this.own_shortcut(&event.keystroke, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .child(self.toolbar(cx))
            .child(
                div()
                    .ml(px(TOOLBAR_GAP))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(div().flex_1().min_h_0().child(content))
                    .when(self.search.replaces(), |d| d.child(self.buttons(cx))),
            )
    }
}
