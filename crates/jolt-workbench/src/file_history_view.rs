// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/history/FileHistoryPanel.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/history/FileHistoryUi.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/history/FileHistoryFilterUi.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/history/FileHistoryTabsManager.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/frame/FrameDiffPreview.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/content/SelectContentTabStep.kt

//! A file's history (`FileHistoryPanel`): the commits that changed it, with what the selected ones changed beside them and, if
//! wanted, the commits' details under them. And the histories that are open, which share a tab of the Git tool window.

use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable, IntoElement, ParentElement as _, Pixels, Point, Render,
    SharedString, Styled as _, Window, div, px,
};
use jolt_git::{Commit, CommitHash, Repository};
use jolt_settings::log_properties::{HISTORY_DETAILS, HISTORY_DIFF_PREVIEW, HISTORY_PREVIEW_AT_THE_BOTTOM};
use jolt_settings::{LogOption, LogProperties, LogPropertiesChanged};
use jolt_ui::action_toolbar::{self, ActionToolbar};
use jolt_ui::filter_component::FilterComponent;
use jolt_ui::list_popup::{ListEntry, ListItem, ListPopup, PopupChain};
use jolt_ui::loading_decorator::LoadingDecorator;
use jolt_ui::popup_menu::{ActionGroups, ActionTexts, MenuEntry, MenuIcon};
use jolt_ui::status_text::StatusLine;
use jolt_ui::{ActionButton, ActiveTheme as _};

use crate::affected_files::AffectedFilesOf;
use crate::change_diff::ChangeRequest;
use crate::change_preview::ChangePreview;
use crate::changes_tree::toggle_entry;
use crate::commit_details_list::{CommitDetailsList, OpenCommit};
use crate::commit_table::{CommitRows, CommitTable, CommitTableEvent};
use crate::contents::{Content, ContentManager, Contents};
use crate::file_history::{self, FileState, History, HistoryError, HistoryQuery};
use crate::filter_popups::{FilterKind, FilterOwner, FilterState};
use crate::go_to_ref::{GoToRefOwner, Shown};
use crate::log_data::{LogData, LogDataEvent, WholeLog};
use crate::log_layout;
use crate::log_view::CommitTarget;
use crate::main_menu::log_message;
use crate::table_properties::{self, PREVIEW_TO_THE_BOTTOM, PREVIEW_TO_THE_RIGHT};

const SHOW_DIFF: &str = "Diff.ShowDiff";
const REFRESH: &str = "Vcs.Log.Refresh";
pub(crate) const SHOW_ALL_AFFECTED: &str = "Vcs.Log.ShowAllAffected";
const PRESENTATION_SETTINGS: &str = "Vcs.FileHistory.PresentationSettings";
const SELECT_IN_LOG: &str = "Vcs.Log.SelectInLog";
const COMMIT_TIMESTAMP: &str = "Vcs.Log.PreferCommitDate";

/// The commit to go to.
enum Target {
    /// The nearest one before it that the history has will do (`jumpToNearestCommit`).
    Nearest(String),
    /// None but this one (`jumpTo`).
    Commit(CommitTarget),
}

/// What a history asks of the workbench.
#[derive(Clone)]
pub(crate) enum HistoryRequest {
    ContextMenu(Point<Pixels>),
    /// `ShowDiffAction`: what the selected commits changed, in the tab that follows the selection.
    ShowDiff(ChangeRequest),
    /// Another change is selected, which that tab follows if it is open.
    PreviewDiff(ChangeRequest),
    /// An action on the selected commits.
    Perform(SharedString),
    /// A link to a commit in the details was followed (`VcsProjectLog.showRevisionInMainLog`).
    ShowInLog(String),
    /// The history doesn't have the commit to go to (`FileHistoryUi.handleCommitNotFound`), which with a whole hash is one of the
    /// log's.
    CommitNotShown(CommitTarget, Option<String>),
    /// A text to go to is neither a reference nor a hash.
    NotAHash(String),
}

/// The file whose history it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HistoryOf {
    /// The repository's folder, and the file from there.
    pub repository_root: PathBuf,
    pub path: PathBuf,
    /// The commit from which its history goes back, if not from the Branch filter's.
    pub revision: Option<String>,
}

impl HistoryOf {
    pub(crate) fn file_name(&self) -> String {
        self.path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// `FileHistoryTabsManager.generateTabName`.
    fn tab_name(&self) -> String {
        let name = self.file_name();
        match &self.revision {
            Some(revision) => format!("{name} ({})", crate::change_diff::short_hash(revision)),
            None => name,
        }
    }
}

pub(crate) struct FileHistoryView {
    of: HistoryOf,
    data: Entity<LogData>,
    log: WholeLog,
    properties: LogProperties,
    table: Entity<CommitTable>,
    details: Entity<CommitDetailsList>,
    preview: Entity<ChangePreview>,
    filter: FilterState,
    /// The file in the commits shown (`FileHistoryModel`).
    files: Vec<FileState>,
    has_graph: bool,
    error: Option<HistoryError>,
    /// Whether the history was read to its end.
    is_read: bool,
    reading: Option<gpui::Task<()>>,
    /// Shows that it is read.
    progress: Entity<LoadingDecorator>,
    /// The commit to go to once the history is read.
    target: Option<Target>,
    go_to_ref: Option<Shown>,
    /// The commits whose details show.
    shown: Vec<String>,
    options_popup: Option<PopupChain>,
}

impl gpui::EventEmitter<HistoryRequest> for FileHistoryView {}

/// `ShowCommitInLogAction.getActionText`, for git.
pub(crate) fn show_in_log_text(cx: &App) -> SharedString {
    log_message("action.Vcs.Log.SelectInLog.text.template", &["Git"], cx)
}

impl FileHistoryView {
    pub(crate) fn new(of: HistoryOf, project_root: &Path, data: Entity<LogData>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let view = cx.weak_entity();
        let table = cx.new(|cx| {
            let empty_text = move |cx: &App| view.upgrade().map(|view| Self::empty_text(&view, cx)).unwrap_or_default();
            CommitTable::new(Vec::new(), empty_text, cx)
        });
        let properties = LogProperties::of_histories(project_root);
        table_properties::apply(&properties, &table, cx);
        cx.observe_global_in::<LogPropertiesChanged>(window, |this, window, cx| this.follow_options(window, cx)).detach();
        cx.subscribe_in(&table, window, |this, table, event: &CommitTableEvent, window, cx| match event {
            CommitTableEvent::SelectionChanged => this.selection_changed(window, cx),
            CommitTableEvent::ContextMenu(position) => cx.emit(HistoryRequest::ContextMenu(*position)),
            CommitTableEvent::DoubleClicked => this.perform(SHOW_DIFF, cx),
            CommitTableEvent::Perform(id) => this.perform(id, cx),
            CommitTableEvent::LayoutChanged => table_properties::keep(&this.properties, table.read(cx)),
            CommitTableEvent::GraphClicked(_) => {}
            CommitTableEvent::OpenCommit(hash) => this.follow_link(hash, cx),
            // Its commits are all read.
            CommitTableEvent::CommitsAwaited(_) | CommitTableEvent::MoreAwaited => {}
        })
        .detach();
        cx.subscribe(&data, |this, _, event: &LogDataEvent, cx| match event {
            LogDataEvent::Read => this.read(cx),
            LogDataEvent::Reading => {
                this.update_progress(cx);
                cx.notify();
            }
            LogDataEvent::CommitsKnown => {}
        })
        .detach();
        let details = cx.new(|cx| CommitDetailsList::new(project_root.to_owned(), cx));
        cx.subscribe(&details, |_, _, OpenCommit(hash), cx| cx.emit(HistoryRequest::ShowInLog(hash.clone()))).detach();
        // `initialFilters`: the revision, or the current branch.
        let branch = Some(vec![of.revision.clone().unwrap_or_else(|| "HEAD".to_owned())]);
        let filter = FilterState::new(crate::log_filters::Filters { branch, ..Default::default() }, properties.clone());
        let mut this = Self {
            of,
            log: WholeLog::default(),
            properties,
            table,
            details,
            preview: cx.new(|cx| ChangePreview::new(project_root.to_owned(), cx)),
            filter,
            files: Vec::new(),
            has_graph: false,
            error: None,
            is_read: false,
            reading: None,
            progress: log_layout::progress(cx),
            target: None,
            go_to_ref: None,
            shown: Vec::new(),
            options_popup: None,
            data,
        };
        if this.data.read(cx).log().graph.is_empty() {
            if !this.data.read(cx).loading() {
                this.data.update(cx, |data, cx| data.refresh(cx));
            }
        } else {
            this.read(cx);
        }
        this
    }

    pub(crate) fn of(&self) -> &HistoryOf {
        &self.of
    }

    pub(crate) fn table(&self) -> &Entity<CommitTable> {
        &self.table
    }

    /// The filters that a tab of the log opened from here takes over (`FileHistoryFilterUi.getFilters`; it has none for a history).
    pub(crate) fn filters_for_log(&self) -> crate::log_view::LogFilters {
        crate::log_view::LogFilters { filters: self.filter.set.clone(), ..Default::default() }
    }

    /// Reads the history again (`FileHistoryUi`'s `VisiblePackRefresher`), its first commits before the others for a filter that
    /// has none shown.
    fn read(&mut self, cx: &mut Context<Self>) {
        let Some(repository) = self.data.read(cx).repository().cloned() else { return };
        let query = HistoryQuery {
            repository,
            path: self.of.path.clone(),
            revision: self.of.revision.clone(),
            branches: self.filter.set.branch.clone(),
            known_paths: self.table.read(cx).rows().paths.paths.clone(),
        };
        let log = self.data.read(cx).log().clone();
        let starts_fast = !self.is_read;
        cx.notify();
        self.reading = Some(cx.spawn(async move |this, cx| {
            if starts_fast {
                let (query, log) = (query.clone(), log.clone());
                let first = cx.background_spawn(async move { query.read_first(log) }).await;
                // An error comes again with the whole history.
                if let Ok(first) = first {
                    this.update(cx, |this, cx| this.show(first, cx)).ok();
                }
            }
            let whole = cx.background_spawn(async move { query.read(log) }).await;
            this.update(cx, |this, cx| {
                this.reading = None;
                this.is_read = true;
                this.update_progress(cx);
                match whole {
                    Ok(history) => {
                        this.error = None;
                        this.show(history, cx);
                    }
                    Err(error) => {
                        this.show(History::default(), cx);
                        this.error = Some(error);
                    }
                }
            })
            .ok();
        }));
        self.update_progress(cx);
    }

    /// See the log's.
    fn update_progress(&mut self, cx: &mut Context<Self>) {
        let loads = self.data.read(cx).loading() || self.reading.is_some();
        self.progress.update(cx, |progress, cx| progress.set_loading(loads, cx));
    }

    fn show(&mut self, history: History, cx: &mut Context<Self>) {
        let History { mut rows, files, has_graph, log } = history;
        rows.bold_users = self.data.read(cx).bold_users();
        rows.repository = self.data.read(cx).repository().cloned();
        self.files = files;
        self.has_graph = has_graph;
        self.log = log;
        let was_empty = self.table.read(cx).rows().is_empty();
        let target = self.target.as_ref().and_then(|target| match target {
            Target::Nearest(hash) => self.row_of(hash, &rows),
            Target::Commit(target) => rows.find(&self.hash_of(target, &rows)?),
        });
        let takes_focus = target.is_some() && matches!(self.target, Some(Target::Commit(_)));
        self.table.update(cx, |table, cx| {
            table.set_rows(rows, true, true, cx);
            if takes_focus {
                table.take_focus(cx);
            }
            if let Some(row) = target {
                table.jump_to_row(row, cx);
            } else if was_empty && !table.rows().is_empty() {
                table.jump_to_row(0, cx);
            }
        });
        if takes_focus {
            self.target = None;
        }
        if self.is_read
            && let Some(asked) = self.target.take()
            && target.is_none()
            && let Target::Commit(asked) = asked
        {
            self.tell_not_shown(asked, cx);
        }
        self.settle_go_to_ref(cx);
        cx.notify();
    }

    /// The hash of a commit to go to, if the log has it.
    fn hash_of(&self, target: &CommitTarget, rows: &CommitRows) -> Option<CommitHash> {
        let graph = &self.log.graph;
        if target.is_text {
            let shown = rows.hash_starting_with(&target.hash);
            return shown.or_else(|| graph.rows_starting_with(&target.hash).next().map(|row| graph.hash(row)));
        }
        CommitHash::parse(&target.hash).filter(|hash| rows.find(hash).is_some() || graph.find(hash).is_some())
    }

    fn tell_not_shown(&mut self, target: CommitTarget, cx: &mut Context<Self>) {
        let hash = self.hash_of(&target, self.table.read(cx).rows()).map(|hash| hash.to_string());
        cx.emit(HistoryRequest::CommitNotShown(target, hash));
    }

    /// The row of a commit, or of the nearest one before it (`findVisibleAncestorRow`).
    fn row_of(&self, hash: &str, rows: &CommitRows) -> Option<usize> {
        let graph = &self.log.graph;
        rows.row_of(hash).or_else(|| {
            let reached = graph.reached_from(Some(graph.row_of(hash)?));
            (0..rows.len()).find(|row| graph.find(&rows.hash(*row)).is_some_and(|row| reached[row]))
        })
    }

    /// Goes to a commit, or to the nearest one before it that changed the file (`jumpToNearestCommit`).
    pub(crate) fn go_to(&mut self, hash: &str, cx: &mut Context<Self>) {
        match self.row_of(hash, self.table.read(cx).rows()) {
            Some(row) if self.is_read => self.table.update(cx, |table, cx| table.jump_to_row(row, cx)),
            _ => self.target = Some(Target::Nearest(hash.to_owned())),
        }
    }

    /// Goes to the commit that a link in a subject leads to (`jumpToHash`).
    fn follow_link(&mut self, hash: &str, cx: &mut Context<Self>) {
        self.go_to_commit(CommitTarget { hash: hash.to_owned(), path: None, is_text: true }, cx);
    }

    pub(crate) fn has_branch_filter(&self) -> bool {
        self.filter.set.branch.is_some()
    }

    /// The commit among those of all branches (`FileHistoryFilterUi.clearFilters` and a jump).
    pub(crate) fn go_to_among_all_branches(&mut self, target: CommitTarget, cx: &mut Context<Self>) {
        self.target = Some(Target::Commit(target));
        self.filter.set.branch = None;
        self.apply_filters(cx);
    }

    fn repository<'a>(&self, cx: &'a App) -> Option<&'a Repository> {
        self.data.read(cx).repository()
    }

    /// What the selected commits changed (`FileHistoryModel.getSelectedChange`).
    pub(crate) fn selected_change(&self, cx: &App) -> Option<ChangeRequest> {
        let table = self.table.read(cx);
        let selected: Vec<usize> = table.selection().rows().collect();
        let change = file_history::selected_change(table.rows(), &self.files, self.has_graph, &selected)?;
        Some(ChangeRequest::revisions(&self.of.repository_root, &change))
    }

    /// The file as the selected commit has it, if there is one and it does (`FileHistoryModel.createRevision`).
    pub(crate) fn selected_version(&self, cx: &App) -> Option<ChangeRequest> {
        let table = self.table.read(cx);
        let row = table.selection().single_row()?;
        let file = self.files.get(row).filter(|file| !file.is_deleted)?;
        let hash = table.rows().hash(row).to_string();
        let after = Some(crate::log_changes::Side { hash, path: file.path.clone() });
        Some(ChangeRequest::revisions(&self.of.repository_root, &crate::log_changes::LogChange::new(None, after)))
    }

    /// All files of the selected commit, if there is one, with the history's file to select among them; and the commits known.
    pub(crate) fn affected_files(&self, cx: &App) -> Option<(AffectedFilesOf, WholeLog)> {
        let table = self.table.read(cx);
        let row = table.selection().single_row()?;
        let of = AffectedFilesOf {
            repository: self.data.read(cx).repository()?.clone(),
            commit: Commit::clone(&*table.rows().known_commit(row)?),
            file: self.files.get(row).map(|file| file.path.clone()),
        };
        Some((of, self.log.clone()))
    }

    fn selection_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let request = self.selected_change(cx);
        if let Some(request) = &request {
            cx.emit(HistoryRequest::PreviewDiff(request.clone()));
        }
        if self.properties.is_on(HISTORY_DIFF_PREVIEW) {
            self.preview.update(cx, |preview, cx| preview.preview(request, window, cx));
        }
        if self.properties.is_on(HISTORY_DETAILS) {
            self.show_details(cx);
        }
        cx.notify();
    }

    fn show_details(&mut self, cx: &mut Context<Self>) {
        let Some(repository) = self.repository(cx).cloned() else { return };
        let table = self.table.read(cx);
        let hashes: Vec<String> = table.selected_hashes().map(|hash| hash.to_string()).collect();
        if hashes == self.shown && !hashes.is_empty() {
            return;
        }
        let known = table.rows().known.clone();
        self.shown = hashes.clone();
        let (log, count) = (self.log.clone(), hashes.len());
        self.details.update(cx, |details, cx| details.show(hashes, count, &known, log, &repository, cx));
    }

    /// The options were changed here or in another history (`PropertiesChangeListener`).
    fn follow_options(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        table_properties::apply(&self.properties, &self.table, cx);
        self.selection_changed(window, cx);
    }

    /// The empty table's text (`updateEmptyText`).
    fn empty_text(view: &Entity<Self>, cx: &App) -> Vec<StatusLine> {
        let this = view.read(cx);
        let weak = view.downgrade();
        let action = move |act: fn(&mut Self, &mut Context<Self>)| {
            let weak = weak.clone();
            move |_: &mut Window, cx: &mut App| {
                weak.update(cx, |this, cx| act(this, cx)).ok();
            }
        };
        let shortened = |text: &str| jolt_ui::text_metrics::shorten_with_ellipsis(&text.replace('\n', " "), 150, 0);
        match &this.error {
            Some(HistoryError::UnsupportedFilter(filter)) => {
                let key = "history.filters.unsupported.error.message";
                let text = ActionTexts::message("messages.GitBundle", key, &[filter], cx).unwrap_or_default();
                let reset = action(|this, cx| {
                    this.filter.set.branch = Some(vec!["HEAD".to_owned()]);
                    this.apply_filters(cx);
                });
                vec![
                    StatusLine::text(shortened(&text), cx),
                    StatusLine::link(log_message("file.history.reset.filters.status.action", &[], cx), reset, cx),
                ]
            }
            Some(HistoryError::Git(error)) => {
                let refresh = action(|this, cx| this.perform(REFRESH, cx));
                vec![
                    StatusLine::text(shortened(error), cx),
                    StatusLine::link(log_message("vcs.log.refresh.status.action", &[], cx), refresh, cx),
                ]
            }
            None if !this.is_read => vec![StatusLine::text(log_message("vcs.log.loading.status", &[], cx), cx)],
            None => vec![StatusLine::text(log_message("file.history.empty.status", &[], cx), cx)],
        }
    }

    /// Whether an action of the toolbar or the menu can be done now.
    pub(crate) fn can_perform(&self, id: &str, cx: &App) -> bool {
        let selected = self.table.read(cx).selection().rows().count();
        match id {
            REFRESH | PRESENTATION_SETTINGS => true,
            SHOW_DIFF | "Diff.ShowStandaloneDiff" => self.selected_change(cx).is_some(),
            // `FileHistoryOneCommitAction`.
            SHOW_ALL_AFFECTED => selected == 1,
            "Vcs.GetVersion" | "Vcs.Log.OpenRepositoryVersion" | "Vcs.Log.AnnotateRevisionAction" => self.selected_version(cx).is_some(),
            // `ShowDiffAfterWithLocalFromFileHistoryActionProvider`.
            "Vcs.ShowDiffWithLocal" => self.selected_version(cx).is_some() && self.local_path().is_file(),
            _ => selected > 0,
        }
    }

    /// Where the file is, or was, in the work tree.
    pub(crate) fn local_path(&self) -> PathBuf {
        self.of.repository_root.join(&self.of.path)
    }

    pub(crate) fn perform(&mut self, id: &str, cx: &mut Context<Self>) {
        match id {
            REFRESH => self.data.update(cx, |data, cx| data.refresh(cx)),
            SHOW_DIFF => {
                if let Some(request) = self.selected_change(cx) {
                    cx.emit(HistoryRequest::ShowDiff(request));
                }
            }
            _ => cx.emit(HistoryRequest::Perform(id.to_owned().into())),
        }
    }

    /// The presentation settings' entries (`Vcs.FileHistory.PresentationSettings`), or those of its group of the preview's places.
    fn option_entries(&self, group: Option<&str>, cx: &App) -> Vec<ListEntry> {
        let is_on = |property| self.properties.is_on(property);
        if group.is_some() {
            return table_properties::location_entries(is_on(HISTORY_PREVIEW_AT_THE_BOTTOM), cx);
        }
        let text = |id: &str| ActionTexts::text(id, None, cx).unwrap_or_default();
        let mut entries = vec![
            ListEntry::Header(log_message("action.vcs.log.show.separator", &[], cx)),
            toggle_entry(COMMIT_TIMESTAMP, text(COMMIT_TIMESTAMP), LogOption::CommitDate.is_on(cx), cx),
            ListEntry::Header(text("Vcs.Log.ToggleColumns")),
        ];
        entries.extend(table_properties::column_entries(&self.properties, cx));
        entries.extend(table_properties::layout_entries(is_on(HISTORY_DETAILS), is_on(HISTORY_DIFF_PREVIEW), cx));
        entries
    }

    fn choose_option(&mut self, id: &str, cx: &mut Context<Self>) {
        match id {
            COMMIT_TIMESTAMP => return LogOption::CommitDate.toggle(cx),
            table_properties::SHOW_DETAILS => self.properties.toggle(HISTORY_DETAILS),
            table_properties::SHOW_DIFF_PREVIEW => self.properties.toggle(HISTORY_DIFF_PREVIEW),
            PREVIEW_TO_THE_BOTTOM | PREVIEW_TO_THE_RIGHT => {
                self.properties.turn(HISTORY_PREVIEW_AT_THE_BOTTOM, id == PREVIEW_TO_THE_BOTTOM)
            }
            _ => _ = table_properties::toggle_column(&self.properties, id),
        }
        LogProperties::tell_changed(cx);
    }

    fn options_popup(&mut self) -> &mut Option<PopupChain> {
        &mut self.options_popup
    }

    /// What Show Diff is called with several commits (`CompareRevisionsFromFileHistoryActionProvider.setTextAndDescription`).
    pub(crate) fn compare_text(&self, cx: &App) -> Option<SharedString> {
        let key = "action.presentation.CompareRevisionsFromFileHistoryActionProvider.text.compare";
        (self.table.read(cx).selection().rows().count() > 1).then(|| log_message(key, &[], cx))
    }

    /// The buttons of an action group of the toolbar.
    fn with_group(&self, mut toolbar: ActionToolbar, group: &str, cx: &mut Context<Self>) -> ActionToolbar {
        for entry in ActionGroups::entries(group, cx) {
            let item = match entry {
                MenuEntry::Item(item) => item,
                MenuEntry::Separator => {
                    toolbar = toolbar.separator();
                    continue;
                }
                _ => continue,
            };
            // Resume Indexing only shows while indexing is paused.
            let (MenuIcon::Path(icon), false) = (item.icon.clone(), item.id == "Vcs.Log.ResumeIndexing") else { continue };
            let id = item.id.clone();
            let button = ActionButton::new(SharedString::from(format!("history-{id}")), icon).disabled(!self.can_perform(&id, cx));
            let button = button.performs(id.clone());
            toolbar = toolbar.button(if id == PRESENTATION_SETTINGS {
                let view = cx.weak_entity();
                button.action(id, None).dropdown(true).on_click_bounds(move |bounds, window, cx| {
                    let (entries, choose) = (Self::option_entries, Self::choose_option);
                    view.update(cx, |_, cx| PopupChain::open_groups_below(bounds, entries, choose, Self::options_popup, window, cx)).ok();
                })
            } else {
                let button = if let Some(text) = self.compare_text(cx).filter(|_| id == SHOW_DIFF) {
                    let help = jolt_ui::help_tooltip::HelpTooltip::new(text);
                    button.help(help.shortcut(jolt_ui::popup_menu::ActionShortcuts::text(SHOW_DIFF, cx)))
                } else if id == SELECT_IN_LOG {
                    button.help(jolt_ui::help_tooltip::HelpTooltip::new(show_in_log_text(cx)))
                } else {
                    button.action(id.clone(), None)
                };
                button.on_click(cx.listener(move |this, _, _, cx| this.perform(&id, cx)))
            });
        }
        toolbar
    }

    /// The toolbar, with its least size and its height.
    fn render_toolbar(&self, window: &mut Window, cx: &mut Context<Self>) -> (AnyElement, gpui::Size<f32>, f32) {
        let insets = action_toolbar::insets(cx.theme());
        let height = FilterComponent::preferred_height(cx).max(action_toolbar::BUTTON_HEIGHT) + insets.top + insets.bottom;
        let (width, branch) = self.filter_component(FilterKind::Branch, window, cx);
        let toolbar = ActionToolbar::new("history-toolbar").height(height).custom(width, branch).separator();
        let toolbar = self.with_group(toolbar, "Vcs.FileHistory.Toolbar", cx);
        let corner = self.with_group(ActionToolbar::new("history-corner").height(height), "Vcs.FileHistory.Toolbar.RightCorner", cx);
        let theme = cx.theme();
        let corner_width = corner.preferred_width(theme);
        let least = gpui::size(toolbar.minimum_width(theme) + corner.minimum_width(theme), action_toolbar::minimum_height(theme));
        let toolbar = div()
            .flex_none()
            .h(px(height))
            .flex()
            .child(div().flex_1().min_w_0().overflow_hidden().child(toolbar))
            .child(div().flex_none().w(px(corner_width)).child(corner));
        (toolbar.into_any_element(), least, height)
    }
}

impl FilterOwner for FileHistoryView {
    fn log_data(&self) -> &Entity<LogData> {
        &self.data
    }

    fn whole_log(&self) -> &WholeLog {
        &self.log
    }

    fn filter(&self) -> &FilterState {
        &self.filter
    }

    fn filter_mut(&mut self) -> &mut FilterState {
        &mut self.filter
    }

    fn apply_filters(&mut self, cx: &mut Context<Self>) {
        self.is_read = false;
        self.read(cx);
    }
}

impl GoToRefOwner for FileHistoryView {
    fn commits(&self) -> &Entity<CommitTable> {
        &self.table
    }

    fn go_to_ref_popup(&mut self) -> &mut Option<Shown> {
        &mut self.go_to_ref
    }

    fn go_to_commit(&mut self, target: CommitTarget, cx: &mut Context<Self>) {
        let rows = self.table.read(cx).rows();
        match self.hash_of(&target, rows).and_then(|hash| rows.find(&hash)) {
            Some(row) => self.table.update(cx, |table, cx| {
                table.take_focus(cx);
                table.jump_to_row(row, cx);
            }),
            None if self.is_read => self.tell_not_shown(target, cx),
            None => self.target = Some(Target::Commit(target)),
        }
    }

    fn awaits_commit(&self) -> bool {
        matches!(self.target, Some(Target::Commit(_)))
    }

    fn forget_awaited(&mut self) {
        self.target = None;
    }

    fn tell_no_hash(&mut self, text: String, cx: &mut Context<Self>) {
        cx.emit(HistoryRequest::NotAHash(text));
    }
}

impl Focusable for FileHistoryView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.table.focus_handle(cx)
    }
}

impl Render for FileHistoryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let table = log_layout::with_progress(&self.table, &self.progress);
        let mut table = div().size_full().flex().flex_col().child(table).into_any_element();
        let shows_details = self.properties.is_on(HISTORY_DETAILS);
        if shows_details {
            let least = log_layout::TABLE_LEAST_HEIGHT;
            table = log_layout::with_details("history-details-splitter", table, least, &self.details).into_any_element();
        }
        let (toolbar, least_toolbar, height) = self.render_toolbar(window, cx);
        let commits = div().size_full().flex().flex_col().child(toolbar).child(div().flex_1().min_h_0().child(table));
        let with_actions = |view: AnyElement, cx: &mut Context<Self>| self.with_go_to_ref(div().size_full().child(view), cx);
        if !self.properties.is_on(HISTORY_DIFF_PREVIEW) {
            return with_actions(commits.into_any_element(), cx);
        }
        let at_the_bottom = self.properties.is_on(HISTORY_PREVIEW_AT_THE_BOTTOM);
        let below = log_layout::least_with_details(log_layout::TABLE_LEAST_HEIGHT, shows_details);
        let least = least_toolbar + gpui::size(0., below);
        let least = least.map(|least| least.max(log_layout::least_with_toolbar(height)));
        let view = log_layout::with_preview("history-preview-splitter", at_the_bottom, commits, least, &self.preview);
        with_actions(view.into_any_element(), cx)
    }
}

/// The histories that are open, in one tab (`FileHistoryTabsManager`).
pub(crate) struct FileHistories {
    contents: Contents<FileHistoryView>,
    /// Whether the tab of all of them is pinned.
    is_pinned: bool,
    project_root: PathBuf,
    /// The log of the project's repository, and those of others whose files' histories are open.
    logs: Vec<(PathBuf, Entity<LogData>)>,
}

/// A request of the history that asks.
impl gpui::EventEmitter<(Entity<FileHistoryView>, HistoryRequest)> for FileHistories {}
/// The last one was closed.
pub(crate) struct NoHistories;
impl gpui::EventEmitter<NoHistories> for FileHistories {}

impl ContentManager for FileHistories {
    type View = FileHistoryView;

    fn contents(&self) -> &Contents<FileHistoryView> {
        &self.contents
    }

    fn contents_mut(&mut self) -> &mut Contents<FileHistoryView> {
        &mut self.contents
    }

    fn emptied(&mut self, cx: &mut Context<Self>) {
        self.is_pinned = false;
        cx.emit(NoHistories);
    }
}

impl FileHistories {
    pub(crate) fn new(project_root: PathBuf, cx: &mut Context<Self>) -> Self {
        Self { contents: Contents::new(cx), is_pinned: false, project_root, logs: Vec::new() }
    }

    /// Selects the history of a file, opening it if it isn't (`showFileHistory`).
    pub(crate) fn show(
        &mut self,
        of: HistoryOf,
        log: &Entity<LogData>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<FileHistoryView> {
        if let Some(index) = self.contents.tabs.iter().position(|tab| *tab.view.read(cx).of() == of) {
            self.select(index, cx);
            return self.contents.tabs[index].view.clone();
        }
        let is_of_project = log.read(cx).repository().is_some_and(|repository| repository.root() == of.repository_root);
        let known = || self.logs.iter().find(|(root, _)| *root == of.repository_root).map(|(_, data)| data.clone());
        let data = if is_of_project { Some(log.clone()) } else { known() };
        let data = data.unwrap_or_else(|| {
            let data = cx.new(|_| LogData::new(of.repository_root.clone()));
            self.logs.push((of.repository_root.clone(), data.clone()));
            data
        });
        let title = of.tab_name().into();
        let view = cx.new(|cx| FileHistoryView::new(of, &self.project_root, data, window, cx));
        let requests = cx.subscribe(&view, |_, view, request: &HistoryRequest, cx| cx.emit((view, request.clone())));
        self.contents.push(Content { view: view.clone(), title, pinned: false, _events: requests });
        cx.notify();
        view
    }

    pub(crate) fn is_pinned(&self) -> bool {
        self.is_pinned
    }

    pub(crate) fn toggle_pinned_tab(&mut self, cx: &mut Context<Self>) {
        self.is_pinned = !self.is_pinned;
        cx.notify();
    }

    /// The name of the histories' tabs' group.
    pub(crate) fn group_name(cx: &App) -> SharedString {
        ActionTexts::message("messages.VcsBundle", "file.history.tab.name", &[], cx).unwrap_or_default()
    }

    /// The tab's title: the group's name and the selected history's (`TabbedContentImpl.getDisplayName`).
    pub(crate) fn title(&self, cx: &App) -> Option<SharedString> {
        let selected = &self.contents.selected()?.title;
        Some(format!("{}: {selected}", Self::group_name(cx)).into())
    }

    /// The histories to choose from (`SelectContentTabStep`), by their numbers.
    pub(crate) fn list(&self, cx: &mut Context<Self>) -> Entity<ListPopup> {
        let tabs = self.contents.tabs.iter().enumerate();
        let entries = tabs.map(|(index, tab)| ListEntry::Item(ListItem::new(index.to_string(), tab.title.clone()))).collect();
        cx.new(|cx| {
            let mut popup = ListPopup::new(None, entries, cx).with_speed_search();
            popup.select_initially(&self.contents.selected.to_string(), cx);
            popup
        })
    }
}
