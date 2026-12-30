//! The page with all worktrees of a repository, which can be hundreds as agents leave them behind: a table that is searched and filtered,
//! what deletes those that are merged, and whether all are trusted.

mod details;

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, FocusHandle, Focusable, FontWeight, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, ParentElement as _, Pixels, Point, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, canvas, div, px,
};
use jolt_git::{Repository, WorktreeCommits};
use jolt_settings::trusted_projects::{self, TrustChanged};
use jolt_ui::application_activation::ApplicationActivation;
use jolt_ui::button::{self, Button};
use jolt_ui::checkbox::{self, CheckBox};
use jolt_ui::current_theme::window as window_theme;
use jolt_ui::icons::general;
use jolt_ui::link_label::LinkLabel;
use jolt_ui::name_matcher::MinusculeMatcher;
use jolt_ui::popup_menu::ActionKeystrokes;
use jolt_ui::press::Releases;
use jolt_ui::scrollbar::{self, Scrollbar};
use jolt_ui::search_field::{self, SearchFieldWithExtension};
use jolt_ui::segmented_button::{Segment, SegmentedButton};
use jolt_ui::speed_search::{Comparator, SpeedSearch, SpeedSearchHost, SpeedSearchInput};
use jolt_ui::text_field::TextField;
use jolt_ui::uniform_list::{ScrollStrategy, UniformListScrollHandle, uniform_list};
use jolt_ui::{ActionButton, ActiveTheme as _, icon};

use super::rows::{self, CHANGES_WIDTH, COLUMN_GAP, ROW_HEIGHT, RowLook, USED_WIDTH};
use super::table::used_text;
use super::{BUTTON_GAP, PADDING, PAGE_BOTTOM, PAGE_SIDE, TOP, WIDTH, changes, usage};
use crate::merged_worktrees::{self, Sweeps};
use crate::project_sidebar::{self, BRANCH, Item, NEW_WORKTREE_TEXT, ProjectSidebar, found_text, name_of};
use crate::project_widget::path_to_display;
use crate::{OpenProjects, WorktreesChanged, worktree_operations};

/// Between the page's rows, and between the parts of the second one.
const GAP: f32 = 14.;
const TOOL_GAP: f32 = 12.;
const FIELD_WIDTH: f32 = 300.;
const BRANCH_WIDTH: f32 = 180.;
const SIZE_WIDTH: f32 = 70.;
/// With less room for the project's folder, the buttons go below it.
const LEAST_TITLE: f32 = 200.;
/// Of two buttons.
const BUTTONS_WIDTH: f32 = 52.;
/// The message keeps this much, and the other columns go before it has less.
const LEAST_MESSAGE: f32 = 160.;

/// The columns that there is room for beside the message and the buttons.
#[derive(Clone, Copy)]
struct Columns {
    branch: bool,
    changes: bool,
    size: bool,
    used: bool,
}

impl Columns {
    fn new(room: f32) -> Self {
        let mut room = room - 2. * PADDING - LEAST_MESSAGE - COLUMN_GAP - BUTTONS_WIDTH;
        let mut has = |width: f32| rows::takes_column(&mut room, width);
        let branch = has(BRANCH_WIDTH);
        let changes = has(CHANGES_WIDTH);
        let used = has(USED_WIDTH);
        Self { branch, changes, used, size: changes && used && has(SIZE_WIDTH) }
    }
}

/// Which of the worktrees show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Filter {
    #[default]
    All,
    NotMerged,
    Merged,
}

impl Filter {
    const ALL: [Self; 3] = [Self::All, Self::NotMerged, Self::Merged];

    fn name(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::NotMerged => "Not Merged",
            Self::Merged => "Merged",
        }
    }

    fn has(self, row: &Row) -> bool {
        match self {
            Self::All => true,
            Self::NotMerged => !row.is_merged,
            Self::Merged => row.is_merged,
        }
    }
}

/// A worktree.
#[derive(Clone, Debug, PartialEq)]
struct Row {
    worktree: jolt_git::Worktree,
    /// The first line of its last commit's message.
    message: SharedString,
    /// Its branch, or the commit that is checked out without one.
    head: SharedString,
    is_merged: bool,
    checked_out: Option<SystemTime>,
}

impl Row {
    fn root(&self) -> &PathBuf {
        &self.worktree.path
    }

    /// Whether its message, its branch or the name of its folder has the text.
    fn has(&self, matcher: &MinusculeMatcher) -> bool {
        [&self.message, &self.head, &name_of(self.root())].into_iter().any(|text| matcher.matches(text))
    }
}

/// What there is to know of the repository.
#[derive(Default, PartialEq)]
struct Read {
    rows: Vec<Row>,
    /// The branch that others are merged into. None if git may not run, or can't tell.
    main: Option<String>,
}

impl Read {
    /// The worktrees beside the repository's own folder, from git too if it `may_run`.
    fn new(repository: &Repository, may_run: bool) -> Self {
        let all = repository.worktrees();
        let commits = match may_run.then(|| repository.worktree_commits(&all)) {
            Some(Ok(commits)) => commits,
            Some(Err(error)) => {
                log::warn!("cannot read the commits of worktrees: {error}");
                WorktreeCommits::default()
            }
            None => WorktreeCommits::default(),
        };
        let row = |worktree: jolt_git::Worktree| {
            // One on a drive that isn't there can't be opened.
            let there = Repository::locate(&worktree.path).filter(|there| there.root() == worktree.path)?;
            let commit = commits.last.get(&worktree.path);
            let message = commit.map(|commit| commit.subject.clone()).or_else(|| there.last_committed());
            Some(Row {
                message: message.map_or_else(|| name_of(&worktree.path), Into::into),
                head: worktree.branch.clone().or_else(|| worktree.detached_at.clone()).unwrap_or_default().into(),
                is_merged: commit.is_some_and(|commit| commit.is_merged),
                checked_out: there.last_used(),
                worktree,
            })
        };
        let rows = all.into_iter().filter(|worktree| !worktree.is_main).filter_map(row).collect();
        Self { rows, main: commits.main }
    }
}

pub(super) struct WorktreesPage {
    /// The project whose repository it is.
    root: PathBuf,
    repository: Option<Repository>,
    /// The folder that the worktrees share, by which they are trusted.
    shared: PathBuf,
    sidebar: Entity<ProjectSidebar>,
    /// The table's.
    focus: FocusHandle,
    field: Entity<TextField>,
    /// Typing in the table goes to the field.
    search: SpeedSearch,
    read: Option<Read>,
    reading: Task<()>,
    filter: Filter,
    matcher: Option<MinusculeMatcher>,
    /// The places in [`Read::rows`] of those that show.
    shown: Vec<usize>,
    /// The one that the keys are at.
    selected: Option<PathBuf>,
    details: details::Details,
    scroll: UniformListScrollHandle,
    scrollbar: Entity<Scrollbar>,
    _subscriptions: Vec<Subscription>,
}

impl WorktreesPage {
    pub fn new(root: PathBuf, sidebar: Entity<ProjectSidebar>, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| {
            let mut field = TextField::new(cx);
            field.clear_on_escape();
            field.claim_keys(&["up", "down"]);
            field
        });
        let repository = Repository::locate(&root);
        let scroll = UniformListScrollHandle::new();
        let bar = scrollbar::for_handle(&scroll.0.borrow().base_handle, cx);
        let subscriptions = vec![
            cx.subscribe(&field, |this, _, _, cx| this.find(cx)),
            // It knows which are open.
            cx.observe(&sidebar, |this, _, cx| this.arrange(cx)),
            cx.observe_global::<WorktreesChanged>(Self::read_again),
            cx.observe_global::<TrustChanged>(Self::read_again),
            cx.observe_global::<Sweeps>(Self::arrange),
            cx.observe_global::<ApplicationActivation>(|this, cx| {
                if ApplicationActivation::is_active(cx) {
                    this.read_again(cx);
                }
            }),
        ];
        let mut this = Self {
            shared: repository.as_ref().map(Repository::shared_dir).unwrap_or_default(),
            repository,
            root,
            sidebar,
            focus: cx.focus_handle().tab_stop(true),
            field,
            search: SpeedSearch::new(Comparator::DEFAULT),
            read: None,
            reading: Task::ready(()),
            filter: Filter::All,
            matcher: None,
            shown: Vec::new(),
            selected: None,
            details: details::Details::default(),
            scroll,
            scrollbar: bar,
            _subscriptions: subscriptions,
        };
        this.read_again(cx);
        this
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The window shows something else from now on.
    pub fn left(&self, cx: &mut App) {
        merged_worktrees::stop_checking(&self.shared, cx);
    }

    /// Whether git may run in the repository, and it has a commit.
    fn can_change(&self) -> bool {
        trusted_projects::is_trusted(&self.root) && self.repository.as_ref().is_some_and(Repository::has_commits)
    }

    fn read_again(&mut self, cx: &mut Context<Self>) {
        let Some(repository) = self.repository.clone() else { return };
        let may_run = trusted_projects::is_trusted(&self.root);
        let read = cx.background_spawn(async move { Read::new(&repository, may_run) });
        self.reading = cx.spawn(async move |this, cx| {
            let read = read.await;
            this.update(cx, |this, cx| {
                let place = this.selected_at();
                this.read = Some(read);
                this.details.read_again();
                this.arrange_from(place, cx);
            })
            .ok();
        });
    }

    /// Those that aren't deleted.
    fn rows(&self) -> &[Row] {
        self.read.as_ref().map(|read| read.rows.as_slice()).unwrap_or_default()
    }

    fn is_open(root: &Path, cx: &App) -> bool {
        OpenProjects::has(root, cx)
    }

    fn last_used(&self, row: &Row, cx: &App) -> Option<i64> {
        self.sidebar.read(cx).last_used(row.root(), row.checked_out)
    }

    /// Puts the open ones first and then those used last, and leaves out what isn't looked for or is deleted.
    fn arrange(&mut self, cx: &mut Context<Self>) {
        self.arrange_from(self.selected_at(), cx);
    }

    /// The same, with the place that the selected one had: if it is deleted, the one there now is selected.
    fn arrange_from(&mut self, place: Option<usize>, cx: &mut Context<Self>) {
        if let Some(mut read) = self.read.take() {
            if let Some(sweep) = merged_worktrees::sweep(&self.shared, cx) {
                read.rows.retain(|row| !sweep.gone.contains(row.root()));
            }
            read.rows.sort_by_cached_key(|row| (!Self::is_open(row.root(), cx), std::cmp::Reverse(self.last_used(row, cx))));
            if read.main.is_none() {
                self.filter = Filter::All;
            }
            let shows = |row: &Row| self.filter.has(row) && self.matcher.as_ref().is_none_or(|matcher| row.has(matcher));
            self.shown = read.rows.iter().enumerate().filter(|(_, row)| shows(row)).map(|(at, _)| at).collect();
            self.read = Some(read);
        }
        let is_there = |root: &PathBuf| self.rows().iter().any(|row| row.root() == root);
        if let Some(place) = place.filter(|_| !self.selected.as_ref().is_some_and(is_there)) {
            self.select(self.shown.len().checked_sub(1).map(|last| place.min(last)), cx);
        }
        cx.notify();
    }

    fn count(&self, filter: Filter) -> usize {
        self.rows().iter().filter(|row| filter.has(row)).count()
    }

    /// Looks for what the field has now. Enter opens the first one then.
    fn find(&mut self, cx: &mut Context<Self>) {
        let text = self.field.read(cx).text().trim().to_owned();
        if self.matcher.as_ref().map(MinusculeMatcher::pattern).unwrap_or_default() == text {
            return;
        }
        self.matcher = (!text.is_empty()).then(|| Comparator::LIST_FILTER.matcher(&text));
        self.arrange(cx);
        self.select(self.matcher.is_some().then_some(0), cx);
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
    }

    fn set_filter(&mut self, filter: Filter, cx: &mut Context<Self>) {
        self.filter = filter;
        self.arrange(cx);
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
    }

    fn shown_row(&self, at: usize) -> Option<&Row> {
        self.rows().get(*self.shown.get(at)?)
    }

    fn selected_at(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        self.shown.iter().position(|&at| self.rows()[at].root() == selected)
    }

    fn select(&mut self, at: Option<usize>, cx: &mut Context<Self>) {
        self.selected = at.and_then(|at| self.shown_row(at)).map(|row| row.root().clone());
        if let Some(at) = at {
            self.scroll.scroll_to_item(at, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    /// The rows in view.
    fn visible(&self) -> Range<usize> {
        let scroll = &self.scroll.0.borrow().base_handle;
        let (top, height) = (f32::from(-scroll.offset().y), f32::from(scroll.bounds().size.height));
        let row = |y: f32| (y / ROW_HEIGHT).max(0.);
        (row(top).floor() as usize).min(self.shown.len())..(row(top + height).ceil() as usize).min(self.shown.len())
    }

    fn open(&mut self, root: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let item = Item::Worktree(root.to_owned());
        self.sidebar.update(cx, |list, cx| list.open_item(&item, window, cx));
    }

    fn delete(&self, root: &Path, cx: &mut App) {
        if self.can_change() {
            worktree_operations::delete_worktree(self.root.clone(), root.to_owned(), cx);
        }
    }

    fn show_menu(&mut self, root: &Path, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = Some(root.to_owned());
        let item = Item::Worktree(root.to_owned());
        self.sidebar.update(cx, |list, cx| list.show_menu(&item, position, window, cx));
        cx.notify();
    }

    /// The menu of the row that the keys are at, a quarter into it at its bottom, as a list's (`ShowPopupMenuAction`).
    fn show_selected_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<()> {
        let at = self.selected_at()?;
        let (view, offset) = {
            let scroll = &self.scroll.0.borrow().base_handle;
            (scroll.bounds(), scroll.offset().y)
        };
        let bottom = view.top() + offset + px(ROW_HEIGHT * (at + 1) as f32 - 1.);
        let position = gpui::point(view.left() + view.size.width / 4., bottom.clamp(view.top(), view.bottom()));
        let root = self.shown_row(at)?.root().clone();
        self.show_menu(&root, position, window, cx);
        Some(())
    }

    /// Where a key that goes through the rows leads.
    fn target(&self, key: &str) -> Option<usize> {
        let last = self.shown.len().checked_sub(1)?;
        let at = self.selected_at();
        let page = (self.visible().len().saturating_sub(2)).max(1);
        Some(match key {
            "down" => at.map_or(0, |at| (at + 1).min(last)),
            "up" => at.map_or(last, |at| at.saturating_sub(1)),
            "pagedown" => (at.unwrap_or(0) + page).min(last),
            "pageup" => at.unwrap_or(0).saturating_sub(page),
            "home" => 0,
            "end" => last,
            _ => return None,
        })
    }

    /// Up, Down and Enter are the table's while something is typed in the field.
    fn field_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        if event.keystroke.modifiers.modified() || !matches!(key, "up" | "down" | "pageup" | "pagedown" | "enter") {
            return;
        }
        cx.stop_propagation();
        match (key, self.selected.clone()) {
            ("enter", Some(root)) => self.open(&root, window, cx),
            ("enter", None) => {}
            _ => self.select(self.target(key), cx),
        }
    }

    /// The keys of the table: those that go through it, Enter and Space open a worktree, Delete deletes it, and Escape ends a search.
    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let selected = self.selected_at().and_then(|at| self.shown_row(at)).map(|row| row.root().clone());
        if ActionKeystrokes::matches("$Delete", key, cx) {
            if let Some(root) = selected {
                self.delete(&root, cx);
            }
            return cx.stop_propagation();
        }
        if key.modifiers.modified() {
            return;
        }
        match (key.key.as_str(), selected) {
            ("enter" | "space", Some(root)) => self.open(&root, window, cx),
            ("escape", _) if self.matcher.is_some() => self.field.update(cx, |field, cx| field.set_text("", cx)),
            (key, _) => match self.target(key) {
                Some(to) => self.select(Some(to), cx),
                None => return,
            },
        }
        cx.stop_propagation();
    }

    fn perform(&mut self, action: &jolt_ui::PerformAction, window: &mut Window, cx: &mut Context<Self>) {
        match action.id.as_ref() {
            jolt_ui::SHOW_CONTEXT_MENU if self.show_selected_menu(window, cx).is_some() => {}
            "Find" => TextField::focus(&self.field, window, cx),
            _ => cx.propagate(),
        }
    }

    /// Whose worktrees these are, and what makes and deletes them.
    fn render_head(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = window_theme::info_foreground(cx.theme());
        let sweep = merged_worktrees::sweep(&self.shared, cx);
        let progress = sweep.map(|sweep| {
            let shared = self.shared.clone();
            let stop = LinkLabel::new("stop-sweep", "Stop").action().on_click(move |_, _, cx| merged_worktrees::stop(&shared, cx));
            div().flex_none().flex().items_center().gap(px(BUTTON_GAP)).child(div().text_color(muted).child(sweep.text())).child(stop)
        });
        let can_change = self.can_change();
        let new = {
            let root = self.root.clone();
            let new = Button::new("new-worktree", NEW_WORKTREE_TEXT).enabled(can_change);
            new.on_click(move |_, _, cx| worktree_operations::new_worktree(root.clone(), None, cx))
        };
        let can_go = |row: &Row| row.is_merged && !row.worktree.is_locked && !Self::is_open(row.root(), cx);
        let delete = self.rows().iter().any(can_go).then(|| {
            let root = self.root.clone();
            let delete = Button::new("delete-merged", "Delete Merged\u{2026}").enabled(can_change && sweep.is_none());
            delete.on_click(move |_, _, cx| merged_worktrees::delete_merged(root.clone(), cx))
        });
        let title = div()
            .flex_1()
            .min_w(px(LEAST_TITLE))
            .flex()
            .gap(px(BUTTON_GAP))
            .child(div().flex_none().font_weight(FontWeight::BOLD).child("Worktrees"))
            .child(div().flex_1().min_w_0().truncate().text_color(muted).child(path_to_display(&self.root)));
        let buttons = div()
            .flex_none()
            .max_w_full()
            .m(px(-button::INSETS))
            .flex()
            .flex_wrap()
            .gap(px(BUTTON_GAP - 2. * button::INSETS))
            .child(new)
            .children(delete);
        div()
            .flex_none()
            .px(px(PADDING))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(BUTTON_GAP))
            .child(title)
            .children(progress)
            .child(buttons)
    }

    /// What looks for worktrees, and whether they are trusted.
    fn render_tools(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let nothing = self.matcher.is_some() && self.shown.is_empty();
        // `ListWithFilter.noHits`.
        let nothing = nothing.then(|| cx.theme().color_or("SearchField.errorBackground", 0x743A3A));
        // As high as a text field, inside its border too.
        let height = search_field::field_height(cx) - 2. * search_field::CONTENT_INSET;
        let field = SearchFieldWithExtension::new("Branch or commit message").editor(self.field.clone()).field_height(height);
        let field = div()
            .flex_none()
            .w(px(FIELD_WIDTH + 2. * search_field::BORDER_INSET))
            .max_w_full()
            .h(px(height + 2. * (search_field::CONTENT_INSET + search_field::BORDER_INSET)))
            .m(px(-search_field::BORDER_INSET))
            .capture_key_down(cx.listener(Self::field_key_down))
            .child(field.when_some(nothing, SearchFieldWithExtension::background));
        let filter = self.read.as_ref().is_some_and(|read| read.main.is_some()).then(|| {
            let this = cx.weak_entity();
            let segments = Filter::ALL.map(|filter| Segment::text(format!("{} {}", filter.name(), self.count(filter))));
            let selected = Filter::ALL.iter().position(|filter| *filter == self.filter);
            let filter = SegmentedButton::new("worktrees-filter", segments.into(), selected).on_select(move |at, _, cx| {
                this.update(cx, |this, cx| this.set_filter(Filter::ALL[at], cx)).ok();
            });
            div().flex_none().m(px(-SegmentedButton::VISUAL_PADDING)).child(filter)
        });
        let shared = self.shared.clone();
        let trust =
            CheckBox::new("trust-worktrees", "Trust all worktrees, including new ones", trusted_projects::trusts_worktrees(&shared));
        let trust = trust.on_toggle(move |is_checked, _, cx| trusted_projects::set_worktrees_trusted(&shared, is_checked, cx));
        let trust = div().flex_none().ml(px(-checkbox::INSETS.1)).mr(px(-checkbox::INSETS.3)).child(trust);
        let line = || div().flex().flex_wrap().items_center().gap(px(TOOL_GAP));
        line()
            .flex_none()
            .px(px(PADDING))
            .justify_between()
            .child(line().max_w_full().child(field).children(filter))
            .children(self.repository.is_some().then_some(trust))
    }

    /// The table, `room` wide.
    fn render_table(&self, room: f32, cx: &mut Context<Self>) -> AnyElement {
        let Some(read) = &self.read else { return div().into_any_element() };
        let muted = window_theme::info_foreground(cx.theme());
        if self.shown.is_empty() {
            let none = if read.rows.is_empty() { "No worktrees" } else { "No worktrees found" };
            return div().px(px(PADDING)).text_color(muted).child(none).into_any_element();
        }
        let columns = Columns::new(room);
        let others = [
            (columns.branch, "Branch", BRANCH_WIDTH),
            (columns.changes, "Changes", CHANGES_WIDTH),
            (columns.size, "Size", SIZE_WIDTH),
            (columns.used, "Last used", USED_WIDTH),
        ];
        let render_rows = cx.processor(move |this: &mut Self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>| {
            this.read_details(cx);
            range.filter_map(|at| this.render_row(at, columns, window, cx)).collect::<Vec<_>>()
        });
        let list = uniform_list("worktrees", self.shown.len(), render_rows).track_scroll(&self.scroll).size_full().pb(px(PAGE_BOTTOM));
        let handle = self.scroll.0.borrow().base_handle.clone();
        let table = scrollbar::vertical_pane(list, &handle, &self.scrollbar, cx).flex_1().min_h_0();
        let head = rows::head("Last commit", &others, BUTTONS_WIDTH, cx.theme());
        div().size_full().flex().flex_col().child(head).child(table).into_any_element()
    }

    fn render_row(&self, at: usize, columns: Columns, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let row = self.shown_row(at)?.clone();
        let root = row.root().clone();
        let has_focus = self.focus.is_focused(window) || self.field.read(cx).is_focused(window);
        let look = RowLook::new(self.selected.as_ref() == Some(&root), has_focus, cx.theme());
        let is_open = Self::is_open(&root, cx);
        let matcher = self.matcher.as_ref();
        let message = found_text(&row.message, None, matcher, ROW_HEIGHT, window, cx).when(!is_open, |text| text.text_color(look.muted));
        let message = div().flex_1().min_w_0().h_full().flex().items_center().gap(px(8.)).child(icon(BRANCH).size(px(16.))).child(message);
        let head = look.cell(BRANCH_WIDTH).h_full().child(found_text(&row.head, None, matcher, ROW_HEIGHT, window, cx));
        let detail = self.details.of(&root, cx);
        let pending = detail.pending.unwrap_or_default();
        let is_trusted = trusted_projects::is_trusted(&root);
        let state = look.cell(CHANGES_WIDTH);
        let state = if worktree_operations::is_deleting(&root, cx) {
            state.child(rows::text("Deleting\u{2026}".into()))
        } else if pending == Default::default() {
            state.children(row.is_merged.then(|| rows::text("Merged".into())))
        } else if is_trusted {
            rows::links(look, changes::links(&root, pending, at))
        } else {
            // In safe mode there is nothing to go to.
            let texts: Vec<_> = changes::texts(pending).into_iter().flatten().map(|text| text.to_string()).collect();
            state.child(rows::text(texts.join(", ").into()))
        };
        let size = look.cell(SIZE_WIDTH).children(detail.size.map(|size| rows::text(usage::disk_amount(size).into())));
        let used = if is_open { Some("Active".into()) } else { self.last_used(&row, cx).map(used_text) };
        let used = look.cell(USED_WIDTH).children(used.map(rows::text));

        let list = self.sidebar.downgrade();
        let item = Item::Worktree(root.clone());
        let close = Rc::new(move |cx: &mut App| _ = list.update(cx, |list, cx| list.close(&item, cx)));
        let closed = close.clone();
        let close_button =
            is_open.then(|| ActionButton::new(("worktree-close", at), general::CLOSE).tooltip("Close").on_click(move |_, _, cx| close(cx)));
        let delete = self.can_change().then(|| {
            let (this, root) = (cx.weak_entity(), root.clone());
            let delete = ActionButton::new(("worktree-delete", at), general::DELETE).tooltip("Delete Worktree\u{2026}");
            delete.on_click(move |_, _, cx| _ = this.update(cx, |this, cx| this.delete(&root, cx)))
        });
        let buttons = rows::buttons(BUTTONS_WIDTH, close_button.into_iter().chain(delete).collect());
        let shown = root.clone();
        let row = look
            .row(("worktree", at), cx.theme())
            .w_full()
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if !event.modifiers().shift {
                    this.open(&root, window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.show_menu(&shown, event.position, window, cx);
                }),
            )
            .child(message)
            .when(columns.branch, |row| row.child(head))
            .when(columns.changes, |row| row.child(state))
            .when(columns.size, |row| row.child(size))
            .when(columns.used, |row| row.child(used))
            .child(buttons)
            .child(Releases::closing(("worktree-close-clicks", at), move |_, _, cx| closed(cx)));
        Some(row.into_any_element())
    }

    /// The page, for the debug port.
    pub fn describe(&self, cx: &App) -> Vec<String> {
        let mut head = format!("worktrees of {}", name_of(&self.root));
        if self.read.as_ref().is_some_and(|read| read.main.is_some()) {
            for filter in Filter::ALL {
                let mark = if filter == self.filter { "*" } else { "" };
                head += &format!(", {mark}{} {}", filter.name(), self.count(filter));
            }
        }
        let text = self.field.read(cx).text();
        head += &if text.is_empty() { String::new() } else { format!(", \"{text}\"") };
        head += if trusted_projects::trusts_worktrees(&self.shared) { ", all trusted" } else { "" };
        head.extend(merged_worktrees::sweep(&self.shared, cx).map(|sweep| format!(", {}", sweep.text())));
        let row = |&at: &usize| {
            let row = &self.rows()[at];
            let mark = if self.selected.as_ref() == Some(row.root()) { "*" } else { " " };
            let detail = self.details.of(row.root(), cx);
            let merged = row.is_merged.then(|| "Merged".into());
            let state: Vec<_> = changes::texts(detail.pending.unwrap_or_default()).into_iter().flatten().chain(merged).collect();
            let size = detail.size.map(usage::disk_amount).unwrap_or_default();
            let used = if Self::is_open(row.root(), cx) { Some("Active".into()) } else { self.last_used(row, cx).map(used_text) };
            format!("{mark} {}\t{}\t{}\t{size}\t{}", row.message, row.head, state.join(", "), used.unwrap_or_default())
        };
        std::iter::once(head).chain(self.shown.iter().map(row)).collect()
    }
}

impl Focusable for WorktreesPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SpeedSearchHost for WorktreesPage {
    fn speed_search(&mut self) -> &mut SpeedSearch {
        &mut self.search
    }

    fn can_search(&self) -> bool {
        true
    }

    fn start_search(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        TextField::focus(&self.field, window, cx);
        self.field.update(cx, |field, cx| {
            field.move_to_end(cx);
            field.type_text(text, cx);
        });
    }

    fn element_count(&self) -> usize {
        0
    }

    fn element_text(&self, _: usize, _: &App) -> Option<String> {
        None
    }

    fn selected_element(&self) -> Option<usize> {
        None
    }

    fn select_element(&mut self, _: usize, _: &mut Context<Self>) {}
}

impl Render for WorktreesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let room = f32::from(window.viewport_size().width - project_sidebar::width(cx)) - 2. * PAGE_SIDE;
        let (this, focus) = (cx.entity(), self.focus.clone());
        let typed = move |window: &mut Window, cx: &mut App| jolt_ui::ide_scale::handle_input(window, &focus, SpeedSearchInput(this), cx);
        let table = div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .flex_1()
            .min_h_0()
            .child(self.render_table(room.min(WIDTH), cx))
            .child(canvas(|_, _, _| {}, move |_, _, window, cx| typed(window, cx)).absolute().size_0());
        let content = div()
            .size_full()
            .max_w(px(WIDTH))
            .flex()
            .flex_col()
            .gap(px(GAP))
            .child(self.render_head(cx))
            .child(self.render_tools(cx))
            .child(table);
        div()
            .size_full()
            .px(px(PAGE_SIDE))
            .pt(px(TOP))
            .flex()
            .flex_col()
            .items_center()
            .on_action(cx.listener(Self::perform))
            .child(content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_that_have_room() {
        let shown = |room: f32| {
            let columns = Columns::new(room);
            let names = [("branch", columns.branch), ("changes", columns.changes), ("size", columns.size), ("used", columns.used)];
            names.into_iter().filter(|(_, shows)| *shows).map(|(name, _)| name).collect::<Vec<_>>().join(" ")
        };
        for (room, names) in
            [(960., "branch changes size used"), (760., "branch changes used"), (640., "branch changes"), (560., "branch used"), (300., "")]
        {
            assert_eq!(shown(room), names, "{room}");
        }
    }
}
