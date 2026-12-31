// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/table/GraphTableModel.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/LoadingDetails.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/actions/GoToParentOrChildAction.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/highlighters/CurrentBranchHighlighter.java

//! What the commits table shows: a view of the log, or of a file's history, that the project's worker made and keeps. The table
//! has the rows in view and those near them, and asks for others as it is scrolled.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use futures::future::BoxFuture;
use gpui::{App, Context, Hsla, SharedString};
use jolt_git::{Commit, CommitHash};
use jolt_protocol::{GitLogKept, GitLogRows, GitLogRowsWanted, ReadGitCommits, ReadGitLogHashes, ReadGitLogRows};
use jolt_ui::date_format;
use jolt_ui::list_selection::ListSelection;
use jolt_ui::notification_balloon::escape_html;
use jolt_ui::strings::shorten_text_with_symbol;
use jolt_util::machine_path::MachinePathBuf;
use jolt_vcs_log::graph::{EdgeHalf, EdgeKind};
use jolt_vcs_log::{KeptRows, LogRefs, LogRow, ranges};

use super::{CommitTable, CommitTableEvent, MAX_ROWS_TO_CALC_WIDTH, MAX_SELECTED_COMMITS};
use crate::commit_links::PrefixLinks;
use crate::git::Repository;
use crate::main_menu::log_message;
use crate::workers;

/// Others than those in view are asked for in blocks of so many rows. The one before and the one after it are there, too, so that
/// the table can be scrolled without waiting.
const BLOCK: usize = 250;
/// How many rows it asks for around those in view if one of these is missing (`GraphTableModel.UP_PRELOAD_COUNT` and
/// `DOWN_PRELOAD_COUNT`), and with a new view.
const BEFORE: usize = 20;
const AFTER: usize = 40;
const WITH_A_VIEW: usize = 100;
/// How many rows it keeps, and how far from those in view once there are more.
const MOST_KEPT: usize = 5000;
const KEPT_AROUND: usize = 1000;

/// The paths a file had, which the root column tells apart by color (`VcsLogColorManager` and the paths of `VisiblePack`), relative
/// to the repository.
#[derive(Default, Clone)]
pub(crate) struct RowPaths {
    pub(crate) paths: Vec<MachinePathBuf>,
    /// Each row's, by its index there.
    pub(crate) of_rows: Vec<Option<usize>>,
}

impl RowPaths {
    /// `hasMultiplePaths`.
    pub(super) fn are_several(&self) -> bool {
        self.paths.len() > 1
    }

    pub(super) fn at(&self, row: usize) -> Option<usize> {
        self.of_rows.get(row).copied().flatten()
    }

    pub(super) fn name(&self, index: usize) -> String {
        self.paths[index].file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
    }
}

/// What the table shows (`VisiblePack`).
#[derive(Default)]
pub(crate) struct CommitRows {
    /// The number that the worker has for the view, if there is one.
    view: Option<u64>,
    len: usize,
    /// Those of its rows that are here.
    loaded: HashMap<usize, Arc<LogRow>>,
    /// The worker can't read the others.
    is_broken: bool,
    /// How wide the graph usually is, in elements (`VisibleGraph.getRecommendedWidth`).
    pub(super) graph_width: usize,
    /// Whether clicks on the graph collapse it (`CollapsedController`).
    pub(crate) is_collapsible: bool,
    /// Whether there may be more than these (`VisiblePack.getCanRequestMore`).
    pub(crate) can_request_more: bool,
    pub(crate) highlights: Highlights,
    pub(crate) paths: RowPaths,
    pub(crate) refs: Arc<LogRefs>,
    /// Where the commits are from.
    pub(crate) repository: Option<Repository>,
}

/// What the table tells apart by colors and fonts (`VcsLogHighlighter`).
#[derive(Default)]
pub(crate) struct Highlights {
    pub(crate) rows: HighlightedRows,
    /// Whether the current user's commits are bold (`MyCommitsHighlighter`).
    pub(crate) are_mine_bold: bool,
    /// Whether merge commits are grey (`MergeCommitsHighlighter`).
    pub(crate) are_merges_gray: bool,
    /// The commits that aren't grey, while a branch is compared with another (`CherryPickedCommitsHighlighter`).
    pub(crate) not_picked: Option<Arc<HashSet<String>>>,
}

/// The rows that have a background of their own while they aren't selected.
#[derive(Default)]
pub(crate) enum HighlightedRows {
    #[default]
    None,
    /// Those of the commits `HEAD` reaches (`CurrentBranchHighlighter`).
    CurrentBranch,
    /// Those that a file history's revision reaches (`FileHistoryUi.RevisionHistoryHighlighter`).
    Revision(Vec<bool>),
}

/// Where an arrow of the graph leads (`GraphAnswer.getCommitToJump`).
pub(super) enum ArrowTarget {
    Row(usize),
    /// A commit that wasn't read: so many-th parent of the row's.
    NotRead(usize, usize),
}

/// The same with what is told about it.
pub(super) enum ArrowTip {
    Commit(Arc<LogRow>),
    Hash(CommitHash),
}

impl CommitRows {
    /// A view with so many rows, of which it has the `first`.
    pub(crate) fn of_view(view: u64, len: usize, graph_width: usize, first: Vec<GitLogRows>) -> Self {
        let mut rows = Self { view: Some(view), len, graph_width, ..Self::default() };
        first.into_iter().for_each(|first| rows.add(first));
        rows
    }

    fn add(&mut self, came: GitLogRows) {
        self.loaded.extend((came.start..self.len).zip(came.rows.into_iter().map(Arc::new)));
    }

    /// Where rows of what showed `before` are now, for rows that are all here. Those whose commits don't show any more are gone.
    fn rows_from(&self, before: &Self, rows: &KeptRows) -> KeptRows {
        let places: HashMap<CommitHash, usize> = self.loaded.iter().map(|(row, shown)| (shown.commit.hash, *row)).collect();
        let now = |row: usize| places.get(&before.hash(row)?).copied();
        let mut followed: Vec<usize> = rows.ranges.iter().cloned().flatten().filter_map(now).collect();
        followed.sort_unstable();
        KeptRows { ranges: ranges(followed), others: rows.others.iter().map(|row| row.and_then(now)).collect() }
    }

    pub(crate) fn view(&self) -> Option<u64> {
        self.view
    }

    pub(crate) fn len(&self) -> usize {
        self.len
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// A row, if it is here.
    pub(crate) fn row(&self, row: usize) -> Option<&Arc<LogRow>> {
        self.loaded.get(&row)
    }

    pub(crate) fn hash(&self, row: usize) -> Option<CommitHash> {
        self.row(row).map(|row| row.commit.hash)
    }

    /// All that are here.
    pub(super) fn loaded(&self) -> impl Iterator<Item = &LogRow> {
        self.loaded.values().map(|row| &**row)
    }

    /// Those that aren't here, from the first one to the last.
    fn missing(&self, rows: Range<usize>) -> Option<Range<usize>> {
        let mut missing = (rows.start..rows.end.min(self.len)).filter(|row| !self.loaded.contains_key(row));
        let first = missing.next()?;
        Some(first..missing.next_back().unwrap_or(first) + 1)
    }

    /// The rows that the edges of `row` lead to, those below it if they are `parents` (`RowInfo.getAdjacentRows`).
    pub(crate) fn relatives(&self, row: usize, parents: bool) -> impl Iterator<Item = usize> {
        let halves = self.row(row).map(|row| row.graph.edges.iter()).into_iter().flatten();
        halves.filter(|half| half.edge.kind != EdgeKind::NotRead).filter_map(move |half| {
            let (from, to) = if parents { (half.edge.up, half.edge.down) } else { (half.edge.down, half.edge.up) };
            (from == row && half.down == parents).then_some(to)
        })
    }

    pub(super) fn half(&self, row: usize, half: usize) -> Option<EdgeHalf> {
        self.row(row)?.graph.edges.get(half).copied()
    }

    /// Whether there is an arrow at the end of this half of an edge.
    pub(super) fn has_arrow(&self, row: usize, half: usize) -> bool {
        self.half(row, half).is_some_and(|half| half.arrow)
    }

    pub(super) fn arrow_target(&self, row: usize, half: usize) -> Option<ArrowTarget> {
        let half = self.half(row, half)?;
        Some(match half.edge.kind {
            EdgeKind::NotRead => ArrowTarget::NotRead(half.edge.up, half.edge.down),
            _ if half.down => ArrowTarget::Row(half.edge.down),
            _ => ArrowTarget::Row(half.edge.up),
        })
    }

    /// The background that the row has unless it is selected.
    pub(super) fn highlight_background(&self, row: usize, theme: &jolt_ui::Theme) -> Option<Hsla> {
        match &self.highlights.rows {
            HighlightedRows::None => None,
            // `CurrentBranchHighlighter.CURRENT_BRANCH_BG`.
            HighlightedRows::CurrentBranch => {
                self.row(row)?.is_on_current_branch.then(|| theme.color_or("VersionControl.Log.Commit.currentBranchBackground", 0x1D2336))
            }
            HighlightedRows::Revision(reached) => {
                reached.get(row)?.then(|| theme.color_or("VersionControl.FileHistory.Commit.selectedBranchBackground", 0x1D2336))
            }
        }
    }
}

/// A commit with its day and time, as the texts about it tell it.
fn described(row: &LogRow, longest_subject: usize) -> (String, [String; 3]) {
    let commit = &row.commit;
    let subject = format!("\"{}\"", shorten_text_with_symbol(&commit.subject, longest_subject, 0, "..."));
    (subject, [commit.author_presentation(), date_format::date(commit.author_time), date_format::time(commit.author_time)])
}

/// What the tooltip of an arrow says, as HTML (`GraphCommitCellController.getArrowTooltipText`).
pub(super) fn arrow_text(tip: &ArrowTip, cx: &App) -> SharedString {
    let row = match tip {
        ArrowTip::Commit(row) => row,
        ArrowTip::Hash(hash) => {
            let hash = hash.to_string();
            return log_message("vcs.log.graph.arrow.tooltip.jump.to.hash", &[crate::change_diff::short_hash(&hash)], cx);
        }
    };
    let (subject, [author, date, time]) = described(row, 50);
    let subject = format!("<b>{}</b>", escape_html(&subject));
    log_message("vcs.log.graph.arrow.tooltip.jump.to.subject.author.date.time", &[&subject, &author, &date, &time], cx)
}

/// `GoToParentOrChildAction.getActionText`: a commit among several to go to.
pub(super) fn action_text(row: &LogRow, cx: &App) -> SharedString {
    let (subject, [author, date, time]) = described(row, 40);
    let hash = row.commit.hash.to_string();
    let hash = crate::change_diff::short_hash(&hash);
    log_message("action.go.to.select.hash.subject.author.date.time", &[hash, &subject, &author, &date, &time], cx)
}

impl CommitTable {
    /// Asks for the rows that are missing: those in view first, for which the window waits a moment, then those near them, and
    /// those that the columns' widths are measured from. One request at a time, since the next one may be about what is in view by
    /// then. Whether some came.
    pub(super) fn load_rows(&mut self, cx: &mut Context<Self>) -> bool {
        let mut came = false;
        while let Some(view) = self.rows.view.filter(|_| self.loading_rows.is_none() && !self.rows.is_broken) {
            let visible = self.visible_rows(cx);
            let near = |before: usize, after: usize| visible.start.saturating_sub(before)..visible.end + after;
            let is_in_view = self.rows.missing(visible.clone()).is_some();
            let missing = if is_in_view {
                self.rows.missing(near(BEFORE, AFTER))
            } else {
                let blocks = near(BLOCK, BLOCK);
                let blocks = blocks.start / BLOCK * BLOCK..blocks.end.div_ceil(BLOCK) * BLOCK;
                // The keys' actions on a selected commit need to know its relatives.
                let selected = || self.selection.single_row().and_then(|row| self.rows.missing(row..row + 1));
                let measured = || if self.awaits_widths.get() { self.rows.missing(0..MAX_ROWS_TO_CALC_WIDTH) } else { None };
                measured().or_else(|| self.rows.missing(blocks)).or_else(selected)
            };
            let Some(Range { start, end }) = missing else { break };
            let answer = workers::ask(&self.project_root, |_| ReadGitLogRows { view, start, end }, cx);
            let later: BoxFuture<_> = if is_in_view {
                match workers::in_time(answer, cx) {
                    Ok(answer) => {
                        came |= self.rows_came(view, answer, cx);
                        continue;
                    }
                    Err(later) => Box::pin(later),
                }
            } else {
                answer
            };
            self.loading_rows = Some(cx.spawn(async move |this, cx| {
                let answer = later.await;
                this.update(cx, |this, cx| {
                    this.loading_rows = None;
                    if this.rows_came(view, answer, cx) {
                        cx.notify();
                    }
                })
                .ok();
            }));
        }
        came
    }

    /// Whether these are rows of what shows.
    fn rows_came(&mut self, view: u64, answer: Option<Option<GitLogRows>>, cx: &mut Context<Self>) -> bool {
        if self.rows.view != Some(view) {
            return false;
        }
        let rows = match answer {
            Some(Some(rows)) if !rows.rows.is_empty() => rows,
            Some(None) => {
                self.rows.is_broken = true;
                cx.emit(CommitTableEvent::ViewGone);
                return false;
            }
            _ => {
                self.rows.is_broken = true;
                return false;
            }
        };
        PrefixLinks::add(&rows.rows, cx);
        self.rows.add(rows);
        self.signatures.changes += 1;
        if self.rows.loaded.len() > MOST_KEPT {
            let (visible, selected) = (self.visible_rows(cx), self.selection.single_row());
            let kept = visible.start.saturating_sub(KEPT_AROUND)..visible.end + KEPT_AROUND;
            self.rows.loaded.retain(|row, _| kept.contains(row) || selected == Some(*row));
        }
        true
    }

    /// The rows to have with the next view, where the columns' widths may be measured again, and what to follow into it.
    pub(crate) fn wanted_rows(&self, measures: bool, cx: &App) -> GitLogRowsWanted {
        let kept = self.rows.view.map(|view| GitLogKept { view, rows: self.rows_to_follow(cx) });
        let most = if measures || self.awaits_widths.get() { MAX_ROWS_TO_CALC_WIDTH } else { WITH_A_VIEW };
        GitLogRowsWanted { least: WITH_A_VIEW, most, kept, around: WITH_A_VIEW }
    }

    /// The selection with its anchor and lead, and the row that keeps its place in the view.
    pub(crate) fn rows_to_follow(&self, cx: &App) -> KeptRows {
        let (_, top) = self.scroll_snapshot(cx);
        let others = vec![self.selection.anchor(), self.selection.lead(), top.map(|(row, _)| row)];
        KeptRows { ranges: ranges(self.selected_rows()), others }
    }

    /// Other rows, which are all here, as those that showed.
    pub(crate) fn set_all_rows(&mut self, rows: CommitRows, cx: &mut Context<Self>) {
        let asked = self.rows_to_follow(cx);
        let now = rows.rows_from(&self.rows, &asked);
        self.set_rows(rows, (&asked, Some(&now)), true, true, cx);
    }

    pub(crate) fn has_same_selection(rows: &KeptRows, other: &KeptRows) -> bool {
        let ends = |rows: &KeptRows| rows.others.iter().copied().take(2).collect::<Vec<_>>();
        rows.ranges == other.ranges && ends(rows) == ends(other)
    }

    /// The selection that [`Self::rows_to_follow`] was made of.
    pub(super) fn followed_selection(rows: &KeptRows) -> ListSelection {
        let other = |index: usize| rows.others.get(index).copied().flatten();
        ListSelection::with_ends(rows.ranges.iter().cloned().flatten(), other(0), other(1))
    }

    pub(super) fn selected_rows(&self) -> impl Iterator<Item = usize> {
        self.selection.rows().filter(|row| *row < self.rows.len())
    }

    /// These rows, which the worker is asked for if they aren't here. Without those that it can't read.
    pub(super) fn read_rows(&self, rows: Vec<usize>, cx: &mut App) -> BoxFuture<'static, Vec<Arc<LogRow>>> {
        let missing = ranges(rows.iter().copied().filter(|row| self.rows.row(*row).is_none()));
        let mut read: HashMap<usize, Arc<LogRow>> = rows.iter().filter_map(|row| Some((*row, self.rows.row(*row)?.clone()))).collect();
        let (view, worker) = (self.rows.view, workers::of_project(&self.project_root, cx));
        Box::pin(async move {
            for Range { start, end } in missing {
                let Some(view) = view else { break };
                let Some(Some(came)) = worker.ask(ReadGitLogRows { view, start, end }).await else { break };
                read.extend((came.start..).zip(came.rows.into_iter().map(Arc::new)));
            }
            rows.iter().filter_map(|row| read.get(row).cloned()).collect()
        })
    }

    /// The hashes of these rows. None if the worker doesn't have the view any more.
    fn read_hashes(&self, rows: Vec<usize>, cx: &mut App) -> BoxFuture<'static, Option<Vec<CommitHash>>> {
        let known: Option<Vec<CommitHash>> = rows.iter().map(|row| self.rows.hash(*row)).collect();
        let Some(view) = self.rows.view.filter(|_| known.is_none()) else { return Box::pin(std::future::ready(known)) };
        let answer = workers::ask(&self.project_root, |_| ReadGitLogHashes { view, rows: ranges(rows) }, cx);
        Box::pin(async move { answer.await.flatten() })
    }

    /// The hashes of the selected commits, in the table's order (`getSelectedRows`).
    pub(crate) fn selected_hashes(&self, cx: &mut App) -> BoxFuture<'static, Option<Vec<CommitHash>>> {
        self.read_hashes(self.selected_rows().collect(), cx)
    }

    /// The selected commits that the log's actions take (`VcsLogUtil.MAX_SELECTED_COMMITS` of them).
    pub(crate) fn action_commits(&self, cx: &mut App) -> BoxFuture<'static, Vec<Commit>> {
        let hashes = self.read_hashes(self.selected_rows().take(MAX_SELECTED_COMMITS).collect(), cx);
        let worker = workers::of_project(&self.project_root, cx);
        Box::pin(async move {
            let hashes = hashes.await.unwrap_or_default();
            if hashes.is_empty() {
                return Vec::new();
            }
            worker.ask(ReadGitCommits { folder: worker.folder(), hashes }).await.unwrap_or_default()
        })
    }

    /// How many commits [`action_commits`](Self::action_commits) gives.
    pub(crate) fn action_commits_count(&self) -> usize {
        self.selected_rows().take(MAX_SELECTED_COMMITS).count()
    }

    /// What the tooltip of an arrow is about. None if it isn't known where it leads.
    pub(super) fn read_arrow_tip(&self, row: usize, half: usize, cx: &mut App) -> BoxFuture<'static, Option<ArrowTip>> {
        match self.rows.arrow_target(row, half) {
            Some(ArrowTarget::Row(target)) => {
                let read = self.read_rows(vec![target], cx);
                Box::pin(async move { read.await.pop().map(ArrowTip::Commit) })
            }
            Some(ArrowTarget::NotRead(of, parent)) => {
                let hash = self.read_hashes(vec![of], cx);
                let worker = workers::of_project(&self.project_root, cx);
                Box::pin(async move {
                    let commits = worker.ask(ReadGitCommits { folder: worker.folder(), hashes: hash.await? }).await?;
                    CommitHash::parse(commits.first()?.parents.get(parent)?).map(ArrowTip::Hash)
                })
            }
            None => Box::pin(std::future::ready(None)),
        }
    }
}
