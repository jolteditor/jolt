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

use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable, IntoElement, ParentElement as _, Pixels, Point, Render,
    SharedString, Styled as _, Window, div, px,
};
use jolt_git::CommitHash;
use jolt_protocol::{FindGitLogCommit, GitFileHistory, ReadGitFileHistory};
use jolt_settings::log_properties::{HISTORY_DETAILS, HISTORY_DIFF_PREVIEW, HISTORY_PREVIEW_AT_THE_BOTTOM};
use jolt_settings::{LogOption, LogProperties, LogPropertiesChanged};
use jolt_ui::action_toolbar::{self, ActionToolbar};
use jolt_ui::filter_component::FilterComponent;
use jolt_ui::list_popup::{ListEntry, PopupChain};
use jolt_ui::loading_decorator::LoadingDecorator;
use jolt_ui::popup_menu::{ActionGroups, ActionTexts, MenuEntry, MenuIcon};
use jolt_ui::status_text::StatusLine;
use jolt_ui::{ActionButton, ActiveTheme as _};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};
use jolt_vcs_log::{CommitPlace, FileInCommit, HistoryError, HistoryHighlight, HistoryQuery, LogRefs};

use crate::affected_files::AffectedFilesOf;
use crate::change_diff::ChangeRequest;
use crate::change_preview::ChangePreview;
use crate::changes_tree::toggle_entry;
use crate::commit_details_list::{CommitDetailsList, OpenCommit};
use crate::commit_table::{CommitRows, CommitTable, CommitTableEvent, HighlightedRows, Highlights, RowPaths};
use crate::contents::Content;
use crate::file_history;
use crate::filter_popups::{FilterKind, FilterOwner, FilterState};
use crate::git::Repository;
use crate::go_to_ref::{GoToRefOwner, Shown};
use crate::log_data::{LogData, LogDataEvent};
use crate::log_layout;
use crate::log_view::CommitTarget;
use crate::main_menu::log_message;
use crate::table_properties::{self, PREVIEW_TO_THE_BOTTOM, PREVIEW_TO_THE_RIGHT};
use crate::workers;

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
    pub repository_root: MachinePathBuf,
    pub path: MachinePathBuf,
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

/// The wait for where the commit to go to is.
struct Finding {
    /// Whether the first commit is selected if it isn't there.
    selects_first: bool,
    _task: gpui::Task<()>,
}

pub(crate) struct FileHistoryView {
    of: HistoryOf,
    data: Entity<LogData>,
    refs: Arc<LogRefs>,
    properties: LogProperties,
    table: Entity<CommitTable>,
    details: Entity<CommitDetailsList>,
    preview: Entity<ChangePreview>,
    filter: FilterState,
    /// The file in the commits shown (`FileHistoryModel`).
    files: Vec<FileInCommit>,
    has_graph: bool,
    error: Option<HistoryError>,
    /// Whether the history was read to its end.
    is_read: bool,
    reading: Option<gpui::Task<()>>,
    /// Shows that it is read.
    progress: Entity<LoadingDecorator>,
    /// The commit to go to once the history is read.
    target: Option<Target>,
    finding: Option<Finding>,
    go_to_ref: Option<Shown>,
    /// The commits whose details show.
    shown: Vec<CommitHash>,
    options_popup: Option<PopupChain>,
}

impl gpui::EventEmitter<HistoryRequest> for FileHistoryView {}

/// `ShowCommitInLogAction.getActionText`, for git.
pub(crate) fn show_in_log_text(cx: &App) -> SharedString {
    log_message("action.Vcs.Log.SelectInLog.text.template", &["Git"], cx)
}

impl FileHistoryView {
    pub(crate) fn new(
        of: HistoryOf,
        project_root: &MachinePath,
        data: Entity<LogData>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let view = cx.weak_entity();
        let table = cx.new(|cx| {
            let empty_text = move |cx: &App| view.upgrade().map(|view| Self::empty_text(&view, cx)).unwrap_or_default();
            CommitTable::new(project_root.to_owned(), Vec::new(), empty_text, cx)
        });
        let properties = LogProperties::of_histories(project_root);
        table_properties::apply(&properties, &table, cx);
        table.update(cx, |table, _| table.set_searchable());
        cx.observe_global_in::<LogPropertiesChanged>(window, |this, window, cx| this.follow_options(window, cx)).detach();
        cx.subscribe_in(&table, window, |this, table, event: &CommitTableEvent, window, cx| match event {
            CommitTableEvent::SelectionChanged => this.selection_changed(window, cx),
            CommitTableEvent::ContextMenu(position) => cx.emit(HistoryRequest::ContextMenu(*position)),
            CommitTableEvent::DoubleClicked => this.perform(SHOW_DIFF, cx),
            CommitTableEvent::Perform(id) => this.perform(id, cx),
            CommitTableEvent::LayoutChanged => table_properties::keep(&this.properties, table.read(cx)),
            CommitTableEvent::GraphClicked(_) => {}
            CommitTableEvent::OpenCommit(hash) => this.follow_link(hash, cx),
            CommitTableEvent::ViewGone => this.read(cx),
            // Its commits are all read.
            CommitTableEvent::MoreAwaited => {}
        })
        .detach();
        cx.subscribe(&data, |this, _, event: &LogDataEvent, cx| match event {
            LogDataEvent::Read => this.read(cx),
            LogDataEvent::Reading => {
                this.update_progress(cx);
                cx.notify();
            }
        })
        .detach();
        let details = cx.new(|cx| CommitDetailsList::new(project_root.to_owned(), cx));
        cx.subscribe(&details, |_, _, OpenCommit(hash), cx| cx.emit(HistoryRequest::ShowInLog(hash.clone()))).detach();
        // `initialFilters`: the revision, or the current branch.
        let branch = Some(vec![of.revision.clone().unwrap_or_else(|| "HEAD".to_owned())]);
        let filter = FilterState::new(jolt_vcs_log::Filters { branch, ..Default::default() }, properties.clone());
        let mut this = Self {
            of,
            refs: Arc::default(),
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
            finding: None,
            go_to_ref: None,
            shown: Vec::new(),
            options_popup: None,
            data,
        };
        if this.data.read(cx).reading() == 0 {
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
        if self.data.read(cx).repository().is_none() {
            return;
        }
        self.refs = self.data.read(cx).refs().clone();
        let known_paths = self.table.read(cx).rows().paths.paths.clone();
        let HistoryOf { path, revision, .. } = self.of.clone();
        let known_paths = known_paths.iter().map(|path| crate::git::plain(path)).collect();
        let branches = self.filter.set.branch.clone();
        let query = HistoryQuery { path: crate::git::plain(&path), revision, branches, known_paths, is_start: false };
        let worker = workers::of_project(&self.of.repository_root, cx);
        let mut replaces = self.table.read(cx).rows().view();
        let starts_fast = !self.is_read;
        cx.notify();
        self.reading = Some(cx.spawn(async move |this, cx| {
            if starts_fast {
                let query = HistoryQuery { is_start: true, ..query.clone() };
                let first = worker.ask(ReadGitFileHistory { folder: worker.folder(), query, replaces }).await;
                // An error comes again with the whole history.
                if let Some(Ok(first)) = first {
                    replaces = Some(first.view);
                    this.update(cx, |this, cx| this.show(Some(first), cx)).ok();
                }
            }
            let whole = worker.ask(ReadGitFileHistory { folder: worker.folder(), query, replaces }).await;
            this.update(cx, |this, cx| {
                this.reading = None;
                this.is_read = true;
                this.update_progress(cx);
                match whole {
                    Some(Ok(history)) => {
                        this.error = None;
                        this.show(Some(history), cx);
                    }
                    Some(Err(error)) => {
                        this.show(None, cx);
                        this.error = Some(error);
                    }
                    None => {}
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

    fn show(&mut self, history: Option<GitFileHistory>, cx: &mut Context<Self>) {
        let has_history = history.is_some();
        let GitFileHistory { view, rows, graph_width, files, paths, has_graph, highlight } = history.unwrap_or_default();
        let mut shown =
            if has_history { CommitRows::of_view(view, rows.rows.len(), graph_width, vec![rows]) } else { CommitRows::default() };
        let data = self.data.read(cx);
        shown.highlights = Highlights {
            rows: match highlight {
                HistoryHighlight::None => HighlightedRows::None,
                HistoryHighlight::CurrentBranch => HighlightedRows::CurrentBranch,
                HistoryHighlight::Revision => HighlightedRows::Revision(files.iter().map(|file| file.is_in_revision).collect()),
            },
            are_mine_bold: data.highlights_mine(),
            ..Highlights::default()
        };
        shown.paths =
            RowPaths { paths: paths.into_iter().map(Into::into).collect(), of_rows: files.iter().map(|file| Some(file.path)).collect() };
        shown.refs = self.refs.clone();
        shown.repository = data.repository().cloned();
        self.files = files;
        self.has_graph = has_graph;
        let was_empty = self.table.read(cx).rows().is_empty();
        self.table.update(cx, |table, cx| table.set_all_rows(shown, cx));
        self.find_target(was_empty, cx);
        cx.notify();
    }

    /// Goes to the commit asked for, once it is known where it is. If it isn't there, or there is none, it may be that the first
    /// commit is to be selected.
    fn find_target(&mut self, selects_first: bool, cx: &mut Context<Self>) {
        let selects_first = selects_first || self.finding.take().is_some_and(|finding| finding.selects_first);
        let (hash, is_start, or_before) = match &self.target {
            Some(Target::Nearest(hash)) => (hash.clone(), false, true),
            Some(Target::Commit(target)) => (target.hash.clone(), target.is_text, false),
            None => return self.target_found(None, selects_first, cx),
        };
        let Some(view) = self.table.read(cx).rows().view() else { return self.target_found(None, selects_first, cx) };
        let place = workers::ask(&self.of.repository_root, |_| FindGitLogCommit { view, hash, is_start, or_before }, cx);
        let task = workers::then(place, self, cx, move |this, place, cx| {
            this.finding = None;
            match place {
                // The worker doesn't have the view any more.
                Some(None) => this.read(cx),
                place => this.target_found(place.flatten(), selects_first, cx),
            }
        });
        if let Some(task) = task {
            self.finding = Some(Finding { selects_first, _task: task });
        }
    }

    fn target_found(&mut self, place: Option<CommitPlace>, selects_first: bool, cx: &mut Context<Self>) {
        let row = if let Some(CommitPlace::Row(row)) = place { Some(row) } else { None };
        let is_commit = matches!(self.target, Some(Target::Commit(_)));
        self.table.update(cx, |table, cx| {
            if row.is_some() && is_commit {
                table.take_focus(cx);
            }
            if let Some(row) = row.or((selects_first && !table.rows().is_empty()).then_some(0)) {
                table.jump_to_row(row, cx);
            }
        });
        // While only the first commits are read, a nearer one may come.
        if self.is_read || row.is_some() && is_commit {
            let target = self.target.take();
            if row.is_none()
                && let Some(Target::Commit(target)) = target
            {
                let hash = match place {
                    Some(CommitPlace::Collapsed(hash) | CommitPlace::FilteredOut(hash)) => Some(hash.to_string()),
                    _ => None,
                };
                cx.emit(HistoryRequest::CommitNotShown(target, hash));
            }
        }
        self.settle_go_to_ref(cx);
    }

    /// Goes to a commit, or to the nearest one before it that changed the file (`jumpToNearestCommit`).
    pub(crate) fn go_to(&mut self, hash: &str, cx: &mut Context<Self>) {
        self.target = Some(Target::Nearest(hash.to_owned()));
        if self.is_read {
            self.find_target(false, cx);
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
        let (hash, path) = (table.rows().hash(row)?.to_string(), table.rows().paths.paths.get(file.path)?.clone());
        let after = Some(crate::log_changes::Side { hash, path });
        Some(ChangeRequest::revisions(&self.of.repository_root, &crate::log_changes::LogChange::new(None, after)))
    }

    /// All files of the selected commit, if there is one, with the history's file to select among them.
    pub(crate) fn affected_files(&self, cx: &App) -> Option<AffectedFilesOf> {
        let table = self.table.read(cx);
        let row = table.selection().single_row()?;
        Some(AffectedFilesOf {
            repository: self.data.read(cx).repository()?.clone(),
            commit: table.rows().hash(row)?,
            file: self.files.get(row).and_then(|file| table.rows().paths.paths.get(file.path).cloned()),
        })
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
        let hashes: Vec<CommitHash> = table.selection().rows().filter_map(|row| table.rows().hash(row)).collect();
        if hashes == self.shown && !hashes.is_empty() {
            return;
        }
        self.shown = hashes.clone();
        let root = &self.of.repository_root;
        self.details.update(cx, |details, cx| details.show(hashes, self.shown.len(), &self.refs, &repository, root, cx));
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
            "Vcs.ShowDiffWithLocal" => self.selected_version(cx).is_some() && crate::files::is_file(&self.local_path(), cx),
            _ => selected > 0,
        }
    }

    /// Where the file is, or was, in the work tree.
    pub(crate) fn local_path(&self) -> MachinePathBuf {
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

    fn refs(&self) -> &Arc<LogRefs> {
        &self.refs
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
        self.target = Some(Target::Commit(target));
        self.find_target(false, cx);
    }

    fn awaits_commit(&self) -> bool {
        matches!(self.target, Some(Target::Commit(_)))
    }

    fn forget_awaited(&mut self) {
        (self.target, self.finding) = (None, None);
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

/// The histories that are open (`FileHistoryTabsManager`).
pub(crate) struct FileHistories {
    tabs: Vec<Content<FileHistoryView>>,
    project_root: MachinePathBuf,
    /// The log of the project's repository, and those of others whose files' histories are open.
    logs: Vec<(MachinePathBuf, Entity<LogData>)>,
}

/// A request of the history that asks.
impl gpui::EventEmitter<(Entity<FileHistoryView>, HistoryRequest)> for FileHistories {}

impl FileHistories {
    pub(crate) fn new(project_root: MachinePathBuf) -> Self {
        Self { tabs: Vec::new(), project_root, logs: Vec::new() }
    }

    /// The history of a file, opened if it isn't (`showFileHistory`).
    pub(crate) fn show(
        &mut self,
        of: HistoryOf,
        log: &Entity<LogData>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<FileHistoryView> {
        if let Some(tab) = self.tabs.iter().find(|tab| *tab.view.read(cx).of() == of) {
            return tab.view.clone();
        }
        let is_of_project = log.read(cx).repository().is_some_and(|repository| repository.root() == of.repository_root);
        let known = || self.logs.iter().find(|(root, _)| *root == of.repository_root).map(|(_, data)| data.clone());
        let data = if is_of_project { Some(log.clone()) } else { known() };
        let data = data.unwrap_or_else(|| {
            let data = cx.new(|cx| LogData::new(of.repository_root.clone(), cx));
            self.logs.push((of.repository_root.clone(), data.clone()));
            data
        });
        let title = of.tab_name().into();
        let view = cx.new(|cx| FileHistoryView::new(of, &self.project_root, data, window, cx));
        let requests = cx.subscribe(&view, |_, view, request: &HistoryRequest, cx| cx.emit((view, request.clone())));
        self.tabs.push(Content { view: view.clone(), title, pinned: false, _events: requests });
        cx.notify();
        view
    }

    pub(crate) fn get(&self, id: gpui::EntityId) -> Option<&Entity<FileHistoryView>> {
        self.tabs.iter().map(|tab| &tab.view).find(|view| view.entity_id() == id)
    }

    pub(crate) fn title(&self, id: gpui::EntityId) -> Option<SharedString> {
        self.tabs.iter().find(|tab| tab.view.entity_id() == id).map(|tab| tab.title.clone())
    }

    /// Lets go of one, and answers it.
    pub(crate) fn close(&mut self, id: gpui::EntityId, cx: &mut Context<Self>) -> Option<Entity<FileHistoryView>> {
        let index = self.tabs.iter().position(|tab| tab.view.entity_id() == id)?;
        cx.notify();
        Some(self.tabs.remove(index).view)
    }

    /// The name of the histories' tabs' group.
    pub(crate) fn group_name(cx: &App) -> SharedString {
        ActionTexts::message("messages.VcsBundle", "file.history.tab.name", &[], cx).unwrap_or_default()
    }
}
