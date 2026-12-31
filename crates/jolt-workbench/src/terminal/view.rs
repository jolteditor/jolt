// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/terminal/frontend/src/com/intellij/terminal/frontend/view/impl/TerminalViewImpl.kt
// - plugins/terminal/frontend/src/com/intellij/terminal/frontend/view/impl/TerminalEditorFactory.kt
// - plugins/terminal/frontend/src/com/intellij/terminal/frontend/view/impl/TerminalCursorPainter.kt
// - plugins/terminal/frontend/src/com/intellij/terminal/frontend/view/impl/TerminalEventDispatcher.kt
// - plugins/terminal/frontend/src/com/intellij/terminal/frontend/view/impl/TerminalMouseEventsHandlerImpl.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/view/CharacterGrid.kt

//! The contents of a terminal tab. The worker runs the terminal and sends the lines that change.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, Bounds, ContentMask, Context, CursorStyle, Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable,
    FontStyle, FontWeight, Hitbox, HitboxBehavior, Hsla, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton as Button,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Render, ScrollEvent, ShapedLine, SharedString, Styled as _,
    Subscription, Task, TextAlign, TextRun, UTF16Selection, Window, canvas, div, fill, point, px, size,
};
use jolt_editor::gutter::{self, GutterGaps, GutterScale};
use jolt_editor::metrics::{EditorMetrics, Spacing};
use jolt_editor::selection_outline::{self, Row, Segment};
use jolt_editor::settings::EditorSettings;
use jolt_protocol::{ShowTerminal, Speaker, StartTerminal, TerminalInput, TerminalLook, TerminalOutput, TerminalSize, TerminalStarted};
use jolt_terminal::{
    CellSize, CellStyle, CursorLook, CursorShape, Key, KeyAction, KeyEvent, Line, Modifiers, MouseAction, MouseButton, MouseEvent,
    MouseTracking, Rgb, Shown, Size, State, Typed, Underline, Update,
};
use jolt_theme::EditorColorsScheme;
use jolt_ui::scrollbar::{self, Axis, ScrollRange, Scrollbar};
use jolt_ui::text_effect::{self, Effect};
use jolt_ui::wheel::Wheel;
use jolt_ui::{ActiveTheme as _, PerformAction, clipboard};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};
use jolt_util::strings::shorten_text_with_ellipsis;

use super::keys;
use super::links::{Links, Looks, Target};
use super::palette::{self, Palette};
use super::rows::{Place, Rows};
use super::scrolling::{Content, Scrolling};
use super::search::TerminalSearch;
use super::selection::{Point, Selection, Unit};
use crate::workers::{self, NewSession};

/// `TerminalModel.MIN_WIDTH` and `MIN_HEIGHT`.
const LEAST: Size = Size { columns: 5, rows: 2 };
/// `TerminalOptionsProvider.maxHistoryLinesCount` limits lines. Ghostty limits their memory.
const SCROLLBACK_BYTES: u64 = 50 << 20;
/// `TerminalCursorPainter.CURSOR_WIDTH`, of bars and underlines.
const CURSOR_THICKNESS: Pixels = px(2.);
/// With more backgrounds than this, as in a picture made of characters, they are painted without rounded corners, which take long.
const MOST_ROUNDED: usize = 1000;
/// The time between scrolls while the mouse is held above or below the text (`EditorImpl.MyScrollingTimer`).
const DRAG_SCROLL_PERIOD: Duration = Duration::from_millis(100);

pub(crate) enum TerminalEvent {
    /// The shell exited, or the terminal no longer exists.
    Exited,
    NewTab,
    Close,
    ContextMenu(gpui::Point<Pixels>),
    /// A link was opened that leads to a file or a folder.
    Open(Target),
    /// The terminal has another name.
    Renamed,
    /// An action on the tab, or one that leaves the terminal.
    Perform(&'static str),
}

/// Where a tab's terminal comes from.
pub(crate) enum Source {
    /// It is started in this folder, or that of this file, once the size of the tab is known.
    New(MachinePathBuf),
    Running(String),
}

pub(crate) struct TerminalView {
    pub(super) root: MachinePathBuf,
    /// The working directory of the shell, or a file in it.
    folder: MachinePathBuf,
    focus_handle: FocusHandle,
    id: Option<String>,
    /// The error of a terminal that couldn't be started.
    error: Option<SharedString>,
    pub(super) shown: Shown,
    pub(super) rows: Rows,
    /// Of the tab.
    title: SharedString,
    default_name: SharedString,
    title_timer: Option<Task<()>>,
    /// See `Content::block_rows`.
    block_rows: Rc<[usize]>,
    pub(super) scrolling: Scrolling,
    connection: Connection,
    scheme: Option<Arc<EditorColorsScheme>>,
    palette: Arc<Palette>,
    look: Option<TerminalLook>,
    size: Option<TerminalSize>,
    grid: Grid,
    /// The width of the view.
    width: Pixels,
    /// The top left of the view in the window.
    view_origin: gpui::Point<Pixels>,
    pub(super) selection: Option<Selection>,
    pub(super) search: Option<TerminalSearch>,
    pub(super) links: Links,
    /// Until a prediction is given up.
    settles: Option<Task<()>>,
    /// The search was closed while it had the focus.
    takes_focus: bool,
    /// The mouse button that is held down, and what its drag does.
    drag: Option<Drag>,
    /// The cell that the last reported mouse event was in.
    reported_cell: Option<(u16, u16)>,
    wheel: Wheel,
    /// The selection to copy once its lines are loaded.
    copies: bool,
    /// Lines that were requested and haven't arrived.
    requested: Option<Range<u64>>,
    /// Text of an input method that isn't final.
    composing: String,
    /// When the cursor's blinking started.
    blink_start: std::time::Instant,
    blink: Option<Task<()>>,
    scrollbar: Entity<Scrollbar>,
    has_focus: bool,
    /// The program has rung the bell since the last paint.
    rings: bool,
    _subscriptions: Vec<Subscription>,
}

enum Connection {
    /// Input is kept until the terminal is started.
    Waiting(Vec<TerminalInput>),
    Open {
        speaker: Speaker<ShowTerminal>,
        is_new: bool,
        _task: Task<()>,
    },
    /// It ended without the terminal's exit.
    Lost,
}

/// The size and the place of the cells.
#[derive(Clone, Copy, Debug, Default)]
struct Grid {
    bounds: Bounds<Pixels>,
    cell_width: f32,
    line_height: f32,
}

enum Drag {
    /// The last position, and the timer that scrolls while it is outside.
    Selecting {
        at: gpui::Point<Pixels>,
        /// Without a selection at the end, it moves the cursor of the shell.
        is_click: bool,
        _scroll: Option<Task<()>>,
    },
    Reported(MouseButton),
    /// A click with the modifier that opens a link.
    Link,
}

/// What is painted.
/// `TerminalTitleUtils.TITLE_UPDATE_DELAY`
const TITLE_UPDATE_DELAY: Duration = Duration::from_millis(300);
const LONGEST_TITLE: usize = 30;

/// `TerminalUi.blockSeparatorRightOffset`, and those of the mark of a failed command.
const BLOCK_SEPARATOR_RIGHT_OFFSET: f32 = 19.;
const ERROR_LINE_Y_OFFSET: f32 = 2.;
const ERROR_LINE_RIGHT_OFFSET: f32 = 9.;
const ERROR_LINE_WIDTH: f32 = 3.;
const ERROR_LINE_ARC: f32 = 4.;

struct Picture {
    background: Hsla,
    /// The rows of each color.
    backgrounds: Vec<(Hsla, Vec<Row>)>,
    separators: Vec<Bounds<Pixels>>,
    /// The marks of failed commands.
    errors: Vec<Bounds<Pixels>>,
    /// Of the separators and the marks.
    block_colors: [Hsla; 2],
    selection: Vec<Row>,
    /// Those of the search, and the current one.
    matches: [Vec<Row>; 2],
    match_colors: [Hsla; 2],
    selection_color: Hsla,
    texts: Vec<(gpui::Point<Pixels>, ShapedLine)>,
    /// Underlines and strikethroughs.
    lines: Vec<TextLine>,
    metrics: EditorMetrics,
    font: (SharedString, Pixels),
    cursor: Option<CursorPicture>,
    hitbox: Hitbox,
}

struct TextLine {
    row: usize,
    top: f32,
    columns: Range<usize>,
    effect: Effect,
    color: Hsla,
}

struct CursorPicture {
    bounds: Bounds<Pixels>,
    color: Hsla,
    is_outline: bool,
    /// Where it starts, relative to the cursor.
    text: Option<(Pixels, ShapedLine)>,
}

impl EventEmitter<TerminalEvent> for TerminalView {}

impl TerminalView {
    pub fn new(root: &MachinePath, source: Source, default_name: SharedString, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        let this = cx.weak_entity();
        let scrollbar = cx.new(|_| {
            Scrollbar::new(Axis::Vertical, true, move |offset, _, cx| {
                this.update(cx, |view, cx| view.scroll(|scrolling, content| scrolling.scroll_to(offset.into(), content), cx)).ok();
            })
        });
        let subscriptions = vec![
            cx.on_focus(&focus_handle, window, Self::check_focus),
            cx.on_blur(&focus_handle, window, Self::check_focus),
            cx.observe_window_activation(window, Self::check_focus),
            cx.observe_global::<NewSession>(|this, cx| {
                if matches!(this.connection, Connection::Lost) && NewSession::concerns(&this.root, cx) {
                    this.connect(cx);
                }
            }),
        ];
        let (id, folder) = match source {
            Source::New(folder) => (None, folder),
            Source::Running(id) => (Some(id), root.to_path_buf()),
        };
        let scheme = cx.theme().editor_scheme().clone();
        let palette = Arc::new(Palette::new(&scheme, cx.theme().is_dark()));
        let mut this = Self {
            root: root.to_path_buf(),
            folder,
            focus_handle,
            id,
            error: None,
            shown: Shown::default(),
            rows: Rows::default(),
            block_rows: Rc::default(),
            scrolling: Scrolling::default(),
            connection: Connection::Waiting(Vec::new()),
            scheme: Some(scheme),
            palette,
            look: None,
            size: None,
            grid: Grid::default(),
            width: px(0.),
            view_origin: gpui::Point::default(),
            selection: None,
            search: None,
            links: Links::default(),
            settles: None,
            takes_focus: false,
            drag: None,
            reported_cell: None,
            wheel: Wheel::default(),
            copies: false,
            requested: None,
            composing: String::new(),
            blink_start: cx.background_executor().now(),
            blink: None,
            scrollbar,
            has_focus: false,
            rings: false,
            title: default_name.clone(),
            default_name,
            title_timer: None,
            _subscriptions: subscriptions,
        };
        if this.id.is_some() {
            this.connect(cx);
        }
        this
    }

    pub fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }

    /// The name that the user gave it.
    pub fn name(&self) -> Option<&str> {
        Some(self.shown.state.name.as_str()).filter(|name| !name.is_empty())
    }

    pub fn rename(&mut self, name: String) {
        self.title = SharedString::from(&name);
        self.shown.state.name.clone_from(&name);
        self.say(TerminalInput::Rename(name));
    }

    /// The text of the tab.
    pub fn title(&self) -> &SharedString {
        &self.title
    }

    /// `TerminalTitle.buildTitle`: the user's name, or the title set by a program while it runs. Without the shell integration, a command
    /// of the shell itself doesn't count.
    fn current_title(&self) -> SharedString {
        let (state, block) = (&self.shown.state, self.shown.blocks.active());
        let runs = state.runs_program || block.is_started && block.exit_code.is_none();
        if let Some(name) = self.name() {
            SharedString::new(name)
        } else if runs && !state.title.trim().is_empty() {
            // `shortenApplicationTitle`
            shorten_text_with_ellipsis(&state.title, LONGEST_TITLE, LONGEST_TITLE / 2).into()
        } else {
            self.default_name.clone()
        }
    }

    /// Not more often than `TITLE_UPDATE_DELAY`.
    fn update_title(&mut self, cx: &mut Context<Self>) {
        if self.title_timer.is_some() || self.current_title() == self.title {
            return;
        }
        self.title = self.current_title();
        cx.emit(TerminalEvent::Renamed);
        self.title_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TITLE_UPDATE_DELAY).await;
            this.update(cx, |this, cx| {
                this.title_timer = None;
                this.update_title(cx);
            })
            .ok();
        }));
    }

    pub fn runs_program(&self) -> bool {
        self.shown.state.runs_program
    }

    /// For the debug port and tests: the text and the state.
    pub fn describe(&self) -> serde_json::Value {
        let extent = self.shown.extent();
        let content = self.content();
        let lines: Vec<_> = (extent.first..extent.end).map(|number| self.shown.line(number).map(|line| line.text.clone())).collect();
        serde_json::json!({
            "id": self.id, "error": self.error, "size": [self.shown.state.size.columns, self.shown.state.size.rows],
            "alternate": self.shown.state.is_alternate, "runs program": self.shown.state.runs_program, "title": self.shown.state.title,
            "first": extent.first, "top": extent.top, "lines": lines, "scroll": self.scrolling.y, "follows": self.scrolling.follows,
            "rows": content.rows, "links": self.links.describe(),
            "cursor": [self.shown.cursor().column, self.shown.cursor().row],
            "search": self.search.as_ref().map(TerminalSearch::describe),
            "selection": self.selection.as_ref().map(|selection| selection.text(&self.shown)),
        })
    }

    fn start(&mut self, size: TerminalSize, look: TerminalLook, cx: &mut Context<Self>) {
        let folder = self.folder.on_machine();
        let request =
            |project: jolt_protocol::WorkerPath| StartTerminal { project, folder, size, look, scrollback_bytes: SCROLLBACK_BYTES };
        let answer = workers::change(&self.root, request, &Default::default(), cx);
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            this.update(cx, |this, cx| {
                match answer {
                    Ok(TerminalStarted::Started(id)) => {
                        this.id = Some(id);
                        this.connect(cx);
                    }
                    Ok(TerminalStarted::Failed(error)) => this.error = Some(error.into()),
                    Err(error) => this.error = Some(error.0.into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        self.links.reconnected();
        let Some(id) = self.id.clone() else { return };
        let (mut received, speaker) = workers::talk(&self.root, |_| ShowTerminal { id }, cx);
        if let Some(size) = self.size {
            speaker.say(TerminalInput::Resize(size));
        }
        if let Some(look) = self.look.clone() {
            speaker.say(TerminalInput::Look(look));
        }
        if self.has_focus {
            speaker.say(TerminalInput::Focus(true));
        }
        if let Some(query) = self.current_query() {
            speaker.say(TerminalInput::Search(query));
        }
        if let Connection::Waiting(input) = &mut self.connection {
            input.drain(..).for_each(|input| speaker.say(input));
        }
        let task = cx.spawn(async move |this, cx| {
            while let Some(output) = received.next().await {
                if this.update(cx, |this, cx| this.take(output, cx)).is_err() {
                    return;
                }
            }
            this.update(cx, |this, _| this.connection = Connection::Lost).ok();
        });
        self.requested = None;
        self.connection = Connection::Open { speaker, is_new: true, _task: task };
    }

    pub(super) fn say(&mut self, input: TerminalInput) {
        match &mut self.connection {
            Connection::Waiting(kept) if matches!(input, TerminalInput::Key(_) | TerminalInput::Paste(_)) => kept.push(input),
            Connection::Open { speaker, .. } => speaker.say(input),
            Connection::Waiting(_) | Connection::Lost => {}
        }
    }

    /// Shows a typed letter before the shell answers, if the connection is slow.
    fn predict(&mut self, input: &TerminalInput, cx: &mut Context<Self>) {
        let typed = match input {
            TerminalInput::Key(event) if event.action == KeyAction::Release => return,
            TerminalInput::Key(event) => {
                let is_plain = event.modifiers == Modifiers::NONE || event.modifiers == event.consumed;
                match event.key {
                    Key::Backspace if is_plain => Typed::Backspace,
                    _ if is_plain && !event.text.is_empty() => Typed::Text(&event.text),
                    _ => Typed::Other,
                }
            }
            _ => Typed::Other,
        };
        let line = self.shown.press(typed, cx.background_executor().now());
        self.rows.update(&self.shown, line);
        self.settle_later(cx);
    }

    /// Gives up a prediction that isn't answered in time.
    fn settle_later(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        self.settles = self.shown.settles_at().map(|at| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(at.saturating_duration_since(now)).await;
                this.update(cx, |this, cx| {
                    let line = this.shown.settle(cx.background_executor().now());
                    this.rows.update(&this.shown, line);
                    this.settle_later(cx);
                    cx.notify();
                })
                .ok();
            })
        });
    }

    fn take(&mut self, output: TerminalOutput, cx: &mut Context<Self>) {
        match output {
            TerminalOutput::Update(update) => self.update(*update, cx),
            TerminalOutput::Bell => {
                self.rings = true;
                cx.notify();
            }
            TerminalOutput::Copy { text, .. } => {
                if let Some(text) = text {
                    clipboard::write(text, cx);
                }
            }
            TerminalOutput::Files { line, links } => self.take_files(line, links, cx),
            TerminalOutput::Exited(_) | TerminalOutput::Missing => cx.emit(TerminalEvent::Exited),
        }
    }

    fn update(&mut self, mut update: Update, cx: &mut Context<Self>) {
        if let Connection::Open { is_new, .. } = &mut self.connection
            && std::mem::take(is_new)
        {
            // The first update has everything.
            self.shown = Shown::default();
            self.rows = Rows::default();
        }
        // The position in the text at the top of the view, which stays there while the user has scrolled up.
        let before = self.content();
        let first = before.row_at(self.scrolling.y);
        let (top, offset) = (self.rows.at(first), self.scrolling.y - before.y(first));

        let found = update.found.take();
        let was_alternate = self.shown.state.is_alternate;
        let mut changed: Vec<u64> = update.changes.iter().map(|change| change.number).collect();
        changed.extend(update.moved.iter().flat_map(|moved| moved.to..moved.to.saturating_add(moved.count)));
        changed.extend(update.skipped.iter().cloned().flatten());
        if self.shown.apply(update).is_err() {
            log::warn!("Terminal {:?}: invalid update", self.id);
            return self.connect(cx);
        }
        self.say(TerminalInput::Updated);
        changed.extend(self.shown.settle(cx.background_executor().now()));
        self.settle_later(cx);
        self.rows.update(&self.shown, changed);
        self.block_rows = self.rows.indexes(self.shown.blocks.all().iter().skip(1).map(|block| block.line)).into();
        if was_alternate != self.shown.state.is_alternate {
            self.selection = None;
            self.scrolling = Scrolling::default();
            // `TerminalViewImpl`: a search ends with the buffer.
            self.takes_focus = self.search.is_some();
            self.end_search(cx);
        }
        if let Some(requested) = &self.requested
            && self.shown.missing(requested.clone()).is_none()
        {
            self.requested = None;
        }

        let content = self.content();
        if self.scrolling.follows || content.is_alternate {
            self.follow(&content);
        } else {
            let offset = if top.line < self.shown.extent().first { 0. } else { offset };
            let y = content.y(self.rows.index(top)) + offset;
            self.scrolling.scroll_to(y, &content);
        }
        self.update_title(cx);
        if let Some(found) = found {
            self.take_found(found, cx);
        }
        self.links.changed();
        self.update_hovered_link(cx);
        self.show_cursor(cx);
        if self.copies {
            self.copy(cx);
        }
        cx.notify();
    }

    fn follow(&mut self, content: &Content) {
        let (rows, first) = (&self.rows, self.shown.extent().first);
        self.scrolling.follow(content, |line| (line >= first).then(|| rows.index(Place { line, row: 0 })));
    }

    /// What the scroll position depends on.
    pub(super) fn content(&self) -> Content {
        let (extent, state, cursor) = (self.shown.extent(), &self.shown.state, self.shown.cursor());
        let screen_top = self.rows.index(Place { line: extent.top, row: extent.rows_above as usize });
        let cursor_row = screen_top + usize::from(cursor.row);
        let is_blank = |number: u64| self.shown.line(number).is_some_and(|line| line.text.trim_end().is_empty());
        let last = (extent.top..extent.end).rev().find(|number| !is_blank(*number)).unwrap_or(extent.top);
        Content {
            rows: self.rows.count().max(cursor_row + 1),
            row_height: self.grid.line_height.max(1.),
            height: self.grid.bounds.size.height.into(),
            screen_top,
            top_line: extent.top,
            last_text: self.rows.index(Place { line: last, row: usize::MAX }).max(screen_top),
            cursor: cursor.is_visible.then_some(cursor_row),
            is_alternate: state.is_alternate,
            block_rows: if state.is_alternate { Rc::default() } else { self.block_rows.clone() },
            has_blocks: self.shown.blocks.active().command.is_some() || !self.block_rows.is_empty(),
        }
    }

    fn scroll(&mut self, scroll: impl FnOnce(&mut Scrolling, &Content), cx: &mut Context<Self>) {
        self.hide_link_hint(cx);
        let content = self.content();
        if !content.is_alternate {
            scroll(&mut self.scrolling, &content);
            cx.notify();
        }
    }

    /// Typing scrolls to the cursor and removes the selection.
    fn type_input(&mut self, input: TerminalInput, cx: &mut Context<Self>) {
        self.selection = None;
        self.predict(&input, cx);
        self.scrolling.follows = true;
        let content = self.content();
        self.follow(&content);
        self.show_cursor(cx);
        self.say(input);
        cx.notify();
    }

    /// Starts the blinking again, so that the cursor shows while it moves.
    fn show_cursor(&mut self, cx: &Context<Self>) {
        self.blink_start = cx.background_executor().now();
        self.blink = None;
    }

    fn check_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let has_focus = window.is_window_active() && self.focus_handle.is_focused(window);
        if has_focus != std::mem::replace(&mut self.has_focus, has_focus) {
            self.say(TerminalInput::Focus(has_focus));
            self.show_cursor(cx);
            cx.notify();
        }
    }

    pub fn paste(&mut self, text: String, cx: &mut Context<Self>) {
        if !text.is_empty() {
            self.type_input(TerminalInput::Paste(text), cx);
        }
    }

    /// Copies the selection, once its lines are loaded.
    fn copy(&mut self, cx: &mut Context<Self>) {
        self.copies = false;
        let Some(selection) = self.selection.as_ref().filter(|selection| !selection.is_empty()) else { return };
        if let Some(missing) = selection.missing(&self.shown) {
            self.copies = true;
            self.request(missing);
        } else {
            clipboard::write(selection.text(&self.shown), cx);
        }
    }

    fn request(&mut self, lines: Range<u64>) {
        let is_requested = |requested: &Range<u64>| requested.start <= lines.start && lines.end <= requested.end;
        if !self.requested.as_ref().is_some_and(is_requested) {
            self.requested = Some(lines.clone());
            self.say(TerminalInput::WantLines(lines));
        }
    }

    pub fn has_selection(&self) -> bool {
        self.selection.as_ref().is_some_and(|selection| !selection.is_empty())
    }

    /// Whether an action applies here (the `update` of each).
    pub fn is_enabled(&self, id: &str) -> bool {
        match id {
            "Terminal.CopySelectedText" => self.has_selection(),
            "Terminal.ClearBuffer" | "Terminal.LineUp" | "Terminal.LineDown" | "Terminal.PageUp" | "Terminal.PageDown" => {
                !self.shown.state.is_alternate
            }
            "Terminal.Find" | "Terminal.Paste" | "Terminal.SelectAll" | "Terminal.NewTab" | "Terminal.CloseTab" => true,
            _ => false,
        }
    }

    pub fn perform(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match id {
            "Terminal.Find" | "Find" => self.find(window, cx),
            "FindNext" if self.search.is_some() => self.step_match(true, cx),
            "FindPrevious" if self.search.is_some() => self.step_match(false, cx),
            "Terminal.CopySelectedText" | "$Copy" => self.copy(cx),
            "Terminal.Paste" | "$Paste" => self.paste(clipboard::read(cx).unwrap_or_default(), cx),
            "Terminal.SelectAll" | "$SelectAll" => {
                self.selection = Some(Selection::all(&self.shown));
                cx.notify();
            }
            "Terminal.ClearBuffer" => {
                self.selection = None;
                self.scrolling = Scrolling::default();
                self.say(TerminalInput::Clear);
            }
            "Terminal.LineUp" => self.scroll(|scrolling, content| scrolling.scroll_by_rows(-1, content), cx),
            "Terminal.LineDown" => self.scroll(|scrolling, content| scrolling.scroll_by_rows(1, content), cx),
            "Terminal.PageUp" => self.scroll(|scrolling, content| scrolling.scroll_by_pages(-1, content), cx),
            "Terminal.PageDown" => self.scroll(|scrolling, content| scrolling.scroll_by_pages(1, content), cx),
            "Terminal.MoveToolWindowTabLeft" => cx.emit(TerminalEvent::Perform("move-left")),
            "Terminal.MoveToolWindowTabRight" => cx.emit(TerminalEvent::Perform("move-right")),
            "Terminal.RenameSession" => cx.emit(TerminalEvent::Perform("rename")),
            "Terminal.SwitchFocusToEditor" => cx.emit(TerminalEvent::Perform("editor")),
            "Terminal.NewTab" => cx.emit(TerminalEvent::NewTab),
            "Terminal.CloseTab" => cx.emit(TerminalEvent::Close),
            _ => return false,
        }
        true
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.hide_link_hint(cx);
        // `CancelSelection` and `CloseSearch`, the first of the escape handlers.
        if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
            if self.selection.take().is_some() {
                cx.stop_propagation();
                return cx.notify();
            }
            if self.search.is_some() {
                cx.stop_propagation();
                return self.end_search(cx);
            }
        }
        let action = if event.is_held { KeyAction::Repeat } else { KeyAction::Press };
        if let Some(event) = keys::key_event(&event.keystroke, action) {
            cx.stop_propagation();
            self.type_input(TerminalInput::Key(event), cx);
        }
    }

    /// The cell at a position in the window, relative to the screen's top, if it is in the screen. Outside of the text, it is
    /// the nearest one.
    fn cell_at(&self, at: gpui::Point<Pixels>) -> Option<(u16, u16)> {
        let (content, size) = (self.content(), self.shown.state.size);
        let relative = at - self.grid.bounds.origin;
        let row = ((f32::from(relative.y) + self.scrolling.y - content.y(0)) / content.row_height).floor() as isize;
        let row = (row - content.screen_top as isize).min(size.rows as isize - 1);
        let column = (f32::from(relative.x) / self.grid.cell_width).max(0.) as u16;
        Some((column.min(size.columns.saturating_sub(1)), u16::try_from(row).ok()?))
    }

    /// Sends a mouse event to the program if it takes them (`shouldSendMouseData`). Shift keeps them for the terminal.
    fn report(&mut self, action: MouseAction, button: Option<MouseButton>, at: gpui::Point<Pixels>, modifiers: gpui::Modifiers) -> bool {
        if self.shown.state.mouse == MouseTracking::None || modifiers.shift {
            return false;
        }
        let Some((column, row)) = self.cell_at(at) else { return false };
        if action == MouseAction::Motion && self.reported_cell == Some((column, row)) {
            return true;
        }
        self.reported_cell = Some((column, row));
        let mut held = Modifiers::NONE;
        for (is_held, modifier) in [(modifiers.control, Modifiers::CONTROL), (modifiers.alt, Modifiers::ALT)] {
            if is_held {
                held = held | modifier;
            }
        }
        self.say(TerminalInput::Mouse(MouseEvent { action, button, column, row, modifiers: held }));
        true
    }

    fn point_at(&self, at: gpui::Point<Pixels>) -> Point {
        let content = self.content();
        let relative = at - self.grid.bounds.origin;
        let place = self.rows.at(content.row_at(f32::from(relative.y) + self.scrolling.y));
        let Some(line) = self.shown.line(place.line) else { return Point { line: place.line, offset: 0 } };
        let range = row_range(line, place.row, self.shown.state.size.columns);
        Point { line: place.line, offset: offset_at(line, range, f32::from(relative.x) / self.grid.cell_width) }
    }

    /// The line and the offset of the character under a position in the window.
    pub(super) fn offset_under(&self, at: gpui::Point<Pixels>) -> Option<(u64, usize)> {
        let (place, _) = self.row_under(at)?;
        let line = self.shown.line(place.line)?;
        let column = f32::from(at.x - self.grid.bounds.left()) / self.grid.cell_width;
        let cells = cells_of(line, row_range(line, place.row, self.shown.state.size.columns));
        let cell = cells.iter().find(|cell| cell.column as f32 <= column && column < (cell.column + usize::from(cell.columns)) as f32)?;
        Some((place.line, cell.range.start))
    }

    /// The row under a position in the window, and its top.
    fn row_under(&self, at: gpui::Point<Pixels>) -> Option<(Place, Pixels)> {
        let (content, bounds) = (self.content(), self.grid.bounds);
        let y = f32::from(at.y - bounds.top()) + self.scrolling.y;
        let index = content.row_at(y);
        let top = content.y(index);
        let is_inside = bounds.contains(&at) && index < self.rows.count() && (top..top + content.row_height).contains(&y);
        is_inside.then(|| (self.rows.at(index), bounds.top() + px(top - self.scrolling.y)))
    }

    /// The columns of a line's range that are in the row under a position, and the top of the row.
    pub(super) fn columns_in_row(&self, at: gpui::Point<Pixels>, range: &Range<usize>) -> Option<(Range<usize>, Pixels)> {
        let (place, top) = self.row_under(at)?;
        let line = self.shown.line(place.line)?;
        let cells = cells_of(line, row_range(line, place.row, self.shown.state.size.columns));
        let mut inside = cells.iter().filter(|cell| cell.range.start < range.end && range.start < cell.range.end);
        let first = inside.next()?;
        let last = inside.next_back().unwrap_or(first);
        Some((first.column..last.column + usize::from(last.columns), top))
    }

    pub(super) fn text_left(&self) -> Pixels {
        self.grid.bounds.left()
    }

    pub(super) fn cell_width(&self) -> f32 {
        self.grid.cell_width
    }

    pub(super) fn line_height(&self) -> f32 {
        self.grid.line_height
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // `isFocusedOnPress`
        let is_click = self.has_focus && !event.modifiers.modified();
        self.focus_handle.focus(window, cx);
        cx.stop_propagation();
        let button = match event.button {
            Button::Left => MouseButton::Left,
            Button::Right => MouseButton::Right,
            Button::Middle => MouseButton::Middle,
            Button::Navigate(_) => return,
        };
        if self.press_link(event, cx) {
            self.drag = Some(Drag::Link);
            return;
        }
        self.reported_cell = None;
        if self.report(MouseAction::Press, Some(button), event.position, event.modifiers) {
            self.drag = Some(Drag::Reported(button));
            return;
        }
        match event.button {
            Button::Left => {
                let (at, unit) = (self.point_at(event.position), Unit::of_clicks(event.click_count));
                match &mut self.selection {
                    Some(selection) if event.modifiers.shift && event.click_count == 1 => selection.extend_to(at, &self.shown),
                    _ => self.selection = Some(Selection::new(at, unit, &self.shown)),
                }
                self.drag = Some(Drag::Selecting { at: event.position, is_click, _scroll: None });
            }
            // `pasteOnMiddleMouseClick`.
            Button::Middle => {
                let text = if clipboard::system_selection::EXISTS { clipboard::system_selection::read(cx) } else { clipboard::read(cx) };
                self.paste(text.unwrap_or_default(), cx);
            }
            Button::Right => cx.emit(TerminalEvent::ContextMenu(event.position)),
            Button::Navigate(_) => {}
        }
        cx.notify();
    }

    fn mouse_moved(&mut self, event: &MouseMoveEvent, is_over: bool, cx: &mut Context<Self>) {
        if event.pressed_button.is_none() {
            self.move_over_links(is_over.then_some(event.position), event.modifiers, cx);
        }
        match &self.drag {
            Some(Drag::Selecting { .. }) => self.drag_to(event.position, cx),
            Some(Drag::Reported(button)) => {
                if matches!(self.shown.state.mouse, MouseTracking::Drags | MouseTracking::Motion) {
                    self.report(MouseAction::Motion, Some(*button), event.position, event.modifiers);
                }
            }
            None if self.shown.state.mouse == MouseTracking::Motion && self.grid.bounds.contains(&event.position) => {
                self.report(MouseAction::Motion, None, event.position, event.modifiers);
            }
            Some(Drag::Link) | None => {}
        }
    }

    fn drag_to(&mut self, at: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        let is_click = matches!(self.drag, Some(Drag::Selecting { is_click: true, at: start, .. }) if start == at);
        let head = self.point_at(at);
        if let Some(selection) = &mut self.selection {
            selection.extend_to(head, &self.shown);
        }
        let bounds = self.grid.bounds;
        let is_outside = at.y < bounds.top() || at.y > bounds.bottom();
        let scroll = is_outside.then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(DRAG_SCROLL_PERIOD).await;
                this.update(cx, |this, cx| {
                    let Some(Drag::Selecting { at, .. }) = this.drag else { return };
                    let rows = if at.y < this.grid.bounds.top() { -1 } else { 1 };
                    this.scroll(|scrolling, content| scrolling.scroll_by_rows(rows, content), cx);
                    this.drag_to(at, cx);
                })
                .ok();
            })
        });
        self.drag = Some(Drag::Selecting { at, is_click, _scroll: scroll });
        cx.notify();
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        match self.drag.take() {
            Some(Drag::Reported(button)) => {
                self.reported_cell = None;
                self.report(MouseAction::Release, Some(button), event.position, event.modifiers);
            }
            Some(Drag::Selecting { is_click, .. }) => {
                self.selection.take_if(|selection| selection.is_empty());
                if is_click && self.selection.is_none() {
                    self.move_cursor_to(event.position, cx);
                }
                if let Some(selection) = &self.selection
                    && clipboard::system_selection::EXISTS
                {
                    clipboard::system_selection::write(selection.text(&self.shown), cx);
                }
                cx.notify();
            }
            Some(Drag::Link) | None => {}
        }
        self.release_link(event, cx);
    }

    /// Ported from `installPromptClickHandling`: sends arrow keys that move the cursor to the clicked character of the typed command.
    fn move_cursor_to(&mut self, at: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        let (content, extent) = (self.content(), self.shown.extent());
        let relative = at - self.grid.bounds.origin;
        let (y, block) = (f32::from(relative.y) + self.scrolling.y, *self.shown.blocks.active());
        let index = content.row_at(y);
        let (row_top, place, columns) = (content.y(index), self.rows.at(index), usize::from(self.shown.state.size.columns));
        let Some(command) = block.command.filter(|command| block.is_typing() && !content.is_alternate && command.line == place.line) else {
            return;
        };
        // Not in a gap or below the text.
        if !(row_top..row_top + content.row_height).contains(&y) || index >= self.rows.count() {
            return;
        }
        let Some(cursor) =
            self.rows.at(content.screen_top + usize::from(self.shown.cursor().row)).cell(self.shown.cursor().column.into(), columns)
        else {
            return;
        };
        let Some(line) = self.shown.line(place.line).filter(|_| cursor.line == place.line && place.line < extent.end) else { return };
        let clicked = place.row * columns + (f32::from(relative.x) / self.grid.cell_width).max(0.) as usize;
        if clicked < command.cell as usize || cursor.cell < command.cell {
            return;
        }
        let keys = keys_between(line, cursor.cell as usize, clicked);
        let key = if keys < 0 { Key::ArrowLeft } else { Key::ArrowRight };
        for _ in 0..keys.unsigned_abs() {
            let input = TerminalInput::Key(KeyEvent::typed(key, ""));
            self.predict(&input, cx);
            self.say(input);
        }
    }

    fn wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let state = &self.shown.state;
        let goes_to_program = state.mouse != MouseTracking::None && !event.modifiers.shift;
        if goes_to_program || state.is_alternate {
            // On the alternate screen, the worker makes arrow keys of it unless the program takes the mouse.
            let turns = self.wheel.turn(&event.delta);
            let button = if turns < 0 { MouseButton::WheelUp } else { MouseButton::WheelDown };
            let Some((column, row)) = self.cell_at(event.position) else { return };
            for _ in 0..turns.unsigned_abs() {
                let modifiers = Modifiers::NONE;
                self.say(TerminalInput::Mouse(MouseEvent { action: MouseAction::Press, button: Some(button), column, row, modifiers }));
            }
            return;
        }
        let delta = event.delta.pixel_delta(px(self.grid.line_height), self.grid.bounds.size);
        self.scroll(|scrolling, content| scrolling.scroll_to(scrolling.y - f32::from(delta.y), content), cx);
        self.scrollbar.update(cx, |bar, cx| bar.thumb_moved(cx));
    }

    /// Follows the scheme and the caret's settings.
    fn update_look(&mut self, cx: &App) -> TerminalLook {
        let scheme = cx.theme().editor_scheme();
        if !self.scheme.as_ref().is_some_and(|known| Arc::ptr_eq(known, scheme)) {
            self.palette = Arc::new(Palette::new(scheme, cx.theme().is_dark()));
            self.scheme = Some(scheme.clone());
        }
        // `TerminalOptionsProvider.cursorShape`, a block by default.
        let cursor = CursorLook { shape: CursorShape::Block, blinks: EditorSettings::get(cx).blink_caret };
        let look = TerminalLook { colors: self.palette.colors(), cursor };
        if self.look.as_ref() != Some(&look) {
            self.look = Some(look.clone());
            self.say(TerminalInput::Look(look.clone()));
        }
        look
    }

    /// The number of columns and rows that fit (`TerminalUiUtils.calculateTerminalSize`). Insets aren't subtracted.
    fn measure(&mut self, bounds: Bounds<Pixels>, metrics: &EditorMetrics, window: &Window, cx: &mut Context<Self>) {
        let (cell_width, line_height) = (metrics.letter_width, metrics.line_height as f32);
        let was = std::mem::replace(&mut self.grid, Grid { bounds, cell_width, line_height });
        let count = |len: Pixels, one: f32, least: u16| ((f32::from(len) / one) as u16).max(least);
        let screen =
            Size { columns: count(bounds.size.width, cell_width, LEAST.columns), rows: count(bounds.size.height, line_height, LEAST.rows) };
        let device = |len: f32| (len * window.scale_factor()).round() as u32;
        let size = TerminalSize { screen, cell: CellSize { width: device(cell_width), height: device(line_height) } };
        let look = self.update_look(cx);
        if self.size != Some(size) {
            let is_first = self.size.replace(size).is_none();
            if is_first && self.id.is_none() {
                self.start(size, look, cx);
            } else {
                self.say(TerminalInput::Resize(size));
            }
        }
        if was.bounds.size != bounds.size || was.line_height != line_height {
            let content = self.content();
            if self.scrolling.follows {
                self.scrolling.forget_last();
                self.follow(&content);
            } else {
                self.scrolling.scroll_to(self.scrolling.y, &content);
            }
        }
    }

    fn draw(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> Picture {
        let theme = cx.theme();
        // `TerminalFontSettingsService`: the console's font, which is the editor's, with a line and a column spacing of 1.
        let (family, font_size, mut font) = (theme.editor_font_family.clone(), theme.editor_font_size, theme.editor_font());
        let metrics = EditorMetrics::new(&family, font_size, Spacing { line: 1., letter: 0. }, cx);
        // The gutter has only its margins, and the scroll bar may take some room.
        let gutter = GutterScale { editor: metrics.scale, device: window.scale_factor(), gaps: GutterGaps::of(cx.theme()) };
        let gutter = px(gutter::bare_width(gutter));
        let bar = if scrollbar::style(cx) == scrollbar::Style::Legacy { scrollbar::THICKNESS } else { px(0.) };
        if self.width != bounds.size.width {
            self.width = bounds.size.width;
            if self.search.is_some() {
                cx.notify();
            }
        }
        self.view_origin = bounds.origin;
        let area = size((bounds.size.width - gutter - bar).max(px(0.)), bounds.size.height);
        let bounds = Bounds::new(point(bounds.left() + gutter, bounds.top()), area);
        self.measure(bounds, &metrics, window, cx);
        if std::mem::take(&mut self.takes_focus) {
            let handle = self.focus_handle.clone();
            window.defer(cx, move |window, cx| window.focus(&handle, cx));
        }
        let content = self.content();
        let grid = self.grid;
        let scale = window.scale_factor();
        let snap = |at: f32| (at * scale).round() / scale;
        let x = |column: usize| snap(f32::from(bounds.left()) + column as f32 * grid.cell_width);
        let y = |y: f32| snap(f32::from(bounds.top()) + y - self.scrolling.y);
        let top = |row: usize| y(content.y(row));
        let bottom = |row: usize| y(content.y(row) + content.row_height);

        // Letters stay in their cells.
        font.features = gpui::FontFeatures::disable_ligatures();
        let painter = TextPainter { font, size: font_size, metrics: &metrics, palette: &self.palette };
        let scheme_color = |key: &str| cx.theme().scheme_color(key);
        let selection_key = if self.has_focus { "SELECTION_BACKGROUND" } else { "SELECTION_BACKGROUND_INACTIVE" };
        // `TerminalSearchPresentation`: a match, and the current one.
        let match_colors = ["BLOCK_TERMINAL_SEARCH_ENTRY", "BLOCK_TERMINAL_CURRENT_SEARCH_ENTRY"].map(|key| {
            let attributes = cx.theme().scheme_attributes(key);
            let color = |color: Option<jolt_theme::Color>| color.map_or_else(gpui::transparent_black, jolt_ui::hsla);
            (color(attributes.and_then(|found| found.background)), color(attributes.and_then(|found| found.foreground)))
        });
        let mut picture = Picture {
            background: palette::hsla(self.palette.background),
            backgrounds: Vec::new(),
            separators: Vec::new(),
            errors: Vec::new(),
            block_colors: ["BLOCK_TERMINAL_PROMPT_SEPARATOR_COLOR", "BLOCK_TERMINAL_ERROR_BLOCK_STROKE_COLOR"]
                .map(|key| scheme_color(key).unwrap_or(gpui::transparent_black())),
            selection: Vec::new(),
            matches: [Vec::new(), Vec::new()],
            match_colors: match_colors.map(|(background, _)| background),
            selection_color: scheme_color(selection_key).or_else(|| scheme_color("SELECTION_BACKGROUND")).unwrap_or(gpui::blue()),
            texts: Vec::new(),
            lines: Vec::new(),
            metrics,
            font: (family.clone(), font_size),
            cursor: None,
            hitbox: window.insert_hitbox(bounds, HitboxBehavior::Normal),
        };
        let selected_text = scheme_color("SELECTION_FOREGROUND");

        let (first, last) = (content.row_at(self.scrolling.y), content.row_at(self.scrolling.y + content.height));
        let cursor = self.shown.cursor();
        let cursor_row = content.cursor.filter(|_| self.error.is_none() && self.id.is_some());
        let mut missing: Option<Range<u64>> = None;
        let mut colors: HashMap<Rgb, usize> = HashMap::new();
        let looks = Looks::new(palette::hsla(self.palette.foreground), cx);
        let columns = self.shown.state.size.columns;
        for index in first..=last {
            let place = self.rows.at(index);
            let row_top = top(index);
            let mut cursor_cell = None;
            if let Some(line) = self.shown.line(place.line).filter(|_| index < self.rows.count()) {
                let range = row_range(line, place.row, columns);
                let is_last = range.end == line.text.len();
                let selected = self.selection.as_ref().and_then(|selection| selection.on_line(place.line, line));
                let selected =
                    selected.map(|(part, has_break)| (part.start.max(range.start)..part.end.min(range.end), has_break && is_last));
                let cells = cells_of(line, range.clone());
                let column_of = |offset: usize| {
                    let before = cells.iter().take_while(|cell| cell.range.start < offset);
                    before.map(|cell| cell.column + usize::from(cell.columns)).last().unwrap_or(0)
                };
                if let Some((part, has_break)) = &selected
                    && (part.start < part.end || *has_break && part.start == part.end)
                {
                    let after = if *has_break { metrics.stub_width } else { 0. };
                    let (left, right) = (x(column_of(part.start)), x(column_of(part.end)) + after);
                    picture.selection.push(Row { top: row_top, bottom: bottom(index), left, right });
                    // The gap between two blocks is selected like an empty line.
                    if *has_break && bottom(index) < top(index + 1) && index + 1 < self.rows.count() {
                        let (top, bottom, left) = (bottom(index), top(index + 1), x(0));
                        picture.selection.push(Row { top, bottom, left, right: left + metrics.stub_width });
                    }
                }
                for cell in &cells {
                    let background = self.palette.of(&cell.style, false).background;
                    if let Some(background) = background {
                        let (left, right) = (x(cell.column), x(cell.column + usize::from(cell.columns)));
                        let color = palette::hsla(background);
                        let known = *colors.entry(background).or_insert_with(|| {
                            picture.backgrounds.push((color, Vec::new()));
                            picture.backgrounds.len() - 1
                        });
                        let rows = &mut picture.backgrounds[known].1;
                        match rows.last_mut() {
                            Some(last) if last.top == row_top && last.right == left => last.right = right,
                            _ => rows.push(Row { top: row_top, bottom: bottom(index), left, right }),
                        }
                    }
                    if cursor_row == Some(index) && cell.holds(cursor.column.into()) {
                        cursor_cell = Some(cell.clone());
                    }
                }
                // The last color of a character is the one that it has.
                let mut colored = Vec::new();
                for (link, look) in self.links.looks(place.line, line, &self.root, &looks) {
                    let part = link.start.max(range.start)..link.end.min(range.end);
                    if part.start < part.end {
                        let columns = column_of(part.start)..column_of(part.end);
                        let line = |(effect, color)| TextLine { row: index, top: row_top, columns, effect, color };
                        picture.lines.extend(look.effect.map(line));
                        colored.extend(look.color.map(|color| (part, color)));
                    }
                }
                colored.extend(selected.map(|(part, _)| part).zip(selected_text));
                for found in self.search.iter().flat_map(|search| search.matches.in_line(place.line)) {
                    let part = found.start.max(range.start)..found.end.min(range.end);
                    if part.start < part.end {
                        let is_current = self.search.as_ref().is_some_and(|search| search.current == Some(*found));
                        let (left, right) = (x(column_of(part.start)), x(column_of(part.end)));
                        picture.matches[usize::from(is_current)].push(Row { top: row_top, bottom: bottom(index), left, right });
                        colored.push((part, match_colors[usize::from(is_current)].1));
                    }
                }
                for (column, text) in painter.shape(&cells, &colored, window) {
                    picture.texts.push((point(bounds.left() + px(column * grid.cell_width), px(row_top)), text));
                }
                for (cell, effect) in cells.iter().flat_map(|cell| effects_of(&cell.style).map(move |effect| (cell, effect))) {
                    let (left, right) = (cell.column, cell.column + usize::from(cell.columns));
                    let (row, color) = (index, painter.line_color(&cell.style, effect != Effect::StrikeThrough));
                    match picture.lines.iter_mut().rev().take(2).find(|line| (line.row, line.effect, line.color) == (row, effect, color)) {
                        Some(line) if line.columns.end == left => line.columns.end = right,
                        _ => picture.lines.push(TextLine { row, top: row_top, columns: left..right, effect, color }),
                    }
                }
            } else if index < self.rows.count() {
                let number = place.line;
                missing = Some(missing.map_or(number..number + 1, |missing| missing.start.min(number)..missing.end.max(number + 1)));
            }
            if cursor_row == Some(index) {
                picture.cursor = self.draw_cursor(cursor_cell.as_ref(), row_top, &x, &painter, window, cx);
            }
        }
        // `BlockSeparatorRenderer`, `TerminalPromptSeparatorRenderer` with `TerminalPromptLeftAreaRenderer`, and
        // `TerminalBlockLeftErrorRenderer`.
        let blocks = if content.is_alternate { &[] } else { self.shown.blocks.all() };
        let before = content.block_rows.partition_point(|start| *start <= first);
        for (index, block) in blocks.iter().enumerate().skip(before) {
            let start = if index == 0 { 0 } else { content.block_rows.get(index - 1).copied().unwrap_or(usize::MAX) };
            if start > last + 1 {
                break;
            }
            let next = content.block_rows.get(index);
            if index > 0 {
                let (left, width) = match next {
                    Some(_) => (bounds.left(), bounds.size.width - px(BLOCK_SEPARATOR_RIGHT_OFFSET)),
                    None => (bounds.left() - gutter, gutter + bounds.size.width),
                };
                picture.separators.push(Bounds::new(point(left, px(y(content.separator(start)))), size(width, px(1.))));
            }
            if let Some(next) = next.filter(|_| block.has_failed()) {
                let (top, bottom) = (top(start) + ERROR_LINE_Y_OFFSET, bottom(next - 1) - ERROR_LINE_Y_OFFSET);
                let left = bounds.left() - px(ERROR_LINE_RIGHT_OFFSET);
                picture.errors.push(Bounds::new(point(left, px(top)), size(px(ERROR_LINE_WIDTH), px(bottom - top))));
            }
        }
        self.links.keep(self.rows.at(first).line..self.rows.at(last).line + 1);
        if let Some(missing) = missing {
            // Some more on both sides, for scrolling.
            let margin = u64::from(self.shown.state.size.rows);
            self.request(missing.start.saturating_sub(margin)..missing.end + margin);
        }
        picture
    }

    /// `TerminalCursorPainter`: outlined without the focus, and blinking with it.
    fn draw_cursor(
        &self,
        cell: Option<&Cell>,
        top: f32,
        x: &impl Fn(usize) -> f32,
        painter: &TextPainter,
        window: &mut Window,
        cx: &Context<Self>,
    ) -> Option<CursorPicture> {
        let look = self.shown.state.cursor;
        let settings = EditorSettings::get(cx);
        if self.has_focus && look.blinks {
            let elapsed = cx.background_executor().now() - self.blink_start;
            if elapsed.as_millis() as u64 / settings.blink_period_ms.max(1) % 2 == 1 {
                return None;
            }
        }
        let column = cell.map_or(self.shown.cursor().column.into(), |cell| cell.column);
        let (left, right) = (x(column), x(column + cell.map_or(1, |cell| cell.columns.max(1).into())));
        let bounds = Bounds::new(point(px(left), px(top)), size(px(right - left), px(self.grid.line_height)));
        let foreground = cell.map_or(self.palette.foreground, |cell| self.palette.of(&cell.style, false).foreground);
        let color = palette::hsla(foreground);
        let is_block = look.shape == CursorShape::Block;
        let is_outline = !self.has_focus && is_block;
        let bounds = match look.shape {
            CursorShape::Block => bounds,
            CursorShape::Bar => Bounds { size: size(CURSOR_THICKNESS, bounds.size.height), ..bounds },
            CursorShape::Underline => {
                Bounds { origin: point(bounds.left(), bounds.bottom() - CURSOR_THICKNESS), size: size(bounds.size.width, CURSOR_THICKNESS) }
            }
        };
        let text = cell
            .filter(|_| is_block && !is_outline)
            .and_then(|cell| painter.shape_cell(cell, palette::hsla(self.palette.background), window));
        Some(CursorPicture { bounds, color, is_outline, text })
    }

    /// Paints again when the cursor's blinking changes it.
    fn keep_blinking(&mut self, cx: &mut Context<Self>) {
        if !self.has_focus || !self.shown.state.cursor.blinks || !self.shown.cursor().is_visible {
            self.blink = None;
        } else if self.blink.is_none() {
            let period = EditorSettings::get(cx).blink_period_ms.max(1);
            let elapsed = (cx.background_executor().now() - self.blink_start).as_millis() as u64;
            let left = Duration::from_millis(period - elapsed % period);
            self.blink = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(left).await;
                this.update(cx, |this, cx| {
                    this.blink = None;
                    cx.notify();
                })
                .ok();
            }));
        }
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, picture: Picture, window: &mut Window, cx: &mut Context<Self>) {
        let entity = cx.entity();
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            window.paint_quad(fill(bounds, picture.background));
            let [separator, error] = picture.block_colors;
            picture.separators.iter().for_each(|line| window.paint_quad(fill(*line, separator)));
            picture.errors.iter().for_each(|line| window.paint_quad(fill(*line, error).corner_radii(px(ERROR_LINE_ARC / 2.))));
            let is_picture = picture.backgrounds.iter().map(|(_, rows)| rows.len()).sum::<usize>() > MOST_ROUNDED;
            for (color, rows) in &picture.backgrounds {
                paint_rows(rows, *color, self.grid.line_height, !is_picture, window);
            }
            paint_rows(&picture.selection, picture.selection_color, self.grid.line_height, true, window);
            for (rows, color) in picture.matches.iter().zip(picture.match_colors) {
                paint_rows(rows, color, self.grid.line_height, rows.len() <= MOST_ROUNDED, window);
            }
            let line_height = px(self.grid.line_height);
            for (origin, text) in &picture.texts {
                text.paint(*origin, line_height, TextAlign::Left, None, window, cx).ok();
            }
            let metrics = &picture.metrics;
            let effects = text_effect::Metrics {
                family: &picture.font.0,
                font_size: picture.font.1,
                font: metrics.font,
                descent: metrics.descent as f32,
            };
            for TextLine { top, columns, effect, color, .. } in picture.lines {
                let [left, right] = [columns.start, columns.end].map(|column| (column as f32 * self.grid.cell_width).trunc());
                let (origin, baseline) = (self.grid.bounds.left().into(), top + metrics.ascent as f32);
                text_effect::paint(effect, origin, left, right, baseline, color, effects, window, cx);
            }
            if let Some(cursor) = picture.cursor {
                if cursor.is_outline {
                    let border = gpui::outline(cursor.bounds, cursor.color, gpui::BorderStyle::Solid);
                    window.paint_quad(border);
                } else {
                    window.paint_quad(fill(cursor.bounds, cursor.color));
                }
                if let Some((left, text)) = cursor.text {
                    text.paint(cursor.bounds.origin + point(left, px(0.)), line_height, TextAlign::Left, None, window, cx).ok();
                }
            }
        });
        self.keep_blinking(cx);
        let hitbox = picture.hitbox;
        if std::mem::take(&mut self.rings) {
            window.play_system_bell();
        }
        jolt_ui::ide_scale::handle_input(window, &self.focus_handle, gpui::ElementInputHandler::new(bounds, entity.clone()), cx);
        // A drag goes on outside.
        window.on_mouse_event({
            let entity = entity.clone();
            move |event: &MouseMoveEvent, phase, window, cx| {
                if phase == gpui::DispatchPhase::Bubble {
                    let is_over = hitbox.is_hovered(window);
                    entity.update(cx, |this, cx| this.mouse_moved(event, is_over, cx));
                }
            }
        });
        window.on_mouse_event({
            let entity = entity.clone();
            move |event: &gpui::MouseExitEvent, _, _, cx| entity.update(cx, |this, cx| this.move_over_links(None, event.modifiers, cx))
        });
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if phase == gpui::DispatchPhase::Bubble {
                entity.update(cx, |this, cx| this.mouse_up(event, cx));
            }
        });
        let content = self.content();
        let height = px(self.scrolling.content_height(&content));
        self.scrollbar.read(cx).range().set(ScrollRange { content: height, viewport: bounds.size.height, offset: px(self.scrolling.y) });
    }
}

/// A cell of a row, with its text and style.
#[derive(Clone, Debug)]
struct Cell {
    range: Range<usize>,
    text: SharedString,
    column: usize,
    columns: u8,
    style: CellStyle,
}

impl Cell {
    /// Whether it is a character that monospaced fonts have: Latin, Greek, Cyrillic, box drawing and block elements.
    fn fills_its_cell(&self) -> bool {
        let mut characters = self.text.chars();
        let is_usual = characters.next().is_some_and(|character| matches!(character, '\0'..='\u{52F}' | '\u{2500}'..='\u{259F}'));
        self.columns == 1 && is_usual && characters.next().is_none()
    }

    fn holds(&self, column: usize) -> bool {
        (self.column..self.column + usize::from(self.columns).max(1)).contains(&column)
    }
}

/// The part of a line that is in its row number `row`.
fn row_range(line: &Line, row: usize, columns: u16) -> Range<usize> {
    let starts = line.rows(columns);
    let row = row.min(starts.len() - 1);
    starts[row]..starts.get(row + 1).copied().unwrap_or(line.text.len())
}

fn cells_of(line: &Line, range: Range<usize>) -> Vec<Cell> {
    let mut styles = line.styles.iter().peekable();
    let mut column = 0;
    let inside = line.cells().skip_while(|(cell, _)| cell.start < range.start).take_while(|(cell, _)| cell.start < range.end);
    inside
        .map(|(cell, columns)| {
            while styles.next_if(|(style, _)| style.end <= cell.start).is_some() {}
            let style = styles.peek().filter(|(style, _)| style.start <= cell.start).map(|(_, style)| *style).unwrap_or_default();
            column += usize::from(columns);
            let text = SharedString::new(&line.text[cell.clone()]);
            Cell { text, range: cell, column: column - usize::from(columns), columns, style }
        })
        .collect()
}

fn effects_of(style: &CellStyle) -> impl Iterator<Item = Effect> + use<> {
    let underline = match style.underline {
        Underline::None => None,
        Underline::Single => Some(Effect::LineUnderscore),
        Underline::Double => Some(Effect::BoldLineUnderscore),
        Underline::Curly => Some(Effect::WaveUnderscore),
        Underline::Dotted | Underline::Dashed => Some(Effect::BoldDottedUnderscore),
    };
    underline.into_iter().chain(style.strikethrough.then_some(Effect::StrikeThrough))
}

/// How many characters the cursor passes on the way to the one in the cell `clicked`, negative to the left.
fn keys_between(line: &Line, cursor: usize, clicked: usize) -> isize {
    let (mut end, mut keys) = (0, 0);
    for (_, columns) in line.cells() {
        let start = end;
        end += usize::from(columns);
        if start >= cursor && end <= clicked {
            keys += 1;
        } else if start < cursor && end > clicked {
            keys -= 1;
        }
    }
    keys
}

/// The place between two characters of a row that is nearest to a column.
fn offset_at(line: &Line, range: Range<usize>, column: f32) -> usize {
    let mut passed = 0.;
    for (cell, columns) in line.cells().skip_while(|(cell, _)| cell.start < range.start).take_while(|(cell, _)| cell.start < range.end) {
        let width = f32::from(columns);
        if column < passed + width / 2. {
            return cell.start;
        }
        passed += width;
    }
    range.end
}

struct TextPainter<'a> {
    font: gpui::Font,
    size: Pixels,
    metrics: &'a EditorMetrics,
    palette: &'a Palette,
}

impl TextPainter<'_> {
    fn run(&self, cell: &Cell, color: Option<Hsla>) -> TextRun {
        let style = &cell.style;
        let keeps_color = cell.text.chars().next().is_some_and(palette::keeps_color);
        let color = color.unwrap_or_else(|| palette::hsla(self.palette.of(style, keeps_color).foreground));
        let mut font = self.font.clone();
        if style.bold {
            font.weight = FontWeight::BOLD;
        }
        if style.italic {
            font.style = FontStyle::Italic;
        }
        TextRun { len: cell.text.len(), font, color, background_color: None, underline: None, strikethrough: None }
    }

    fn line_color(&self, style: &CellStyle, is_underline: bool) -> Hsla {
        let own = style.underline_color;
        let style = if is_underline && own != jolt_terminal::Color::Default {
            CellStyle { foreground: own, ..CellStyle::default() }
        } else {
            *style
        };
        palette::hsla(self.palette.of(&style, true).foreground)
    }

    /// Text that isn't as wide as its cells is centered in them (`GridGlyphFragment`).
    fn centered(&self, cell: &Cell, text: &ShapedLine) -> f32 {
        (f32::from(cell.columns) * self.metrics.letter_width - f32::from(text.width)) / 2.
    }

    /// Text by the column it starts in, which isn't whole for centered text. Characters that are as wide as a cell are shaped
    /// together.
    fn shape(&self, cells: &[Cell], colored: &[(Range<usize>, Hsla)], window: &Window) -> Vec<(f32, ShapedLine)> {
        let cell_width = self.metrics.letter_width;
        let mut texts = Vec::new();
        // The column that it starts in, the one after it, and the text.
        let mut group: Option<(usize, usize, String, Vec<TextRun>)> = None;
        let finish = |group: Option<(usize, usize, String, Vec<TextRun>)>, texts: &mut Vec<(f32, ShapedLine)>| {
            if let Some((column, _, text, runs)) = group {
                let text = window.text_system().shape_line(text.into(), self.size, &runs, Some(px(cell_width)));
                texts.push((column as f32, text));
            }
        };
        for cell in cells {
            if cell.text.trim().is_empty() {
                finish(group.take(), &mut texts);
                continue;
            }
            let color = colored.iter().rfind(|(range, _)| range.contains(&cell.range.start)).map(|(_, color)| *color);
            let run = self.run(cell, color);
            if !cell.fills_its_cell() {
                finish(group.take(), &mut texts);
                let text = window.text_system().shape_line(cell.text.clone(), self.size, &[run], None);
                texts.push((cell.column as f32 + self.centered(cell, &text) / cell_width, text));
                continue;
            }
            match &mut group {
                Some((_, end, text, runs)) if *end == cell.column => {
                    *end += 1;
                    text.push_str(&cell.text);
                    let last = runs.last_mut().expect("a run");
                    let is_same = TextRun { len: run.len, ..last.clone() } == run;
                    if is_same { last.len += run.len } else { runs.push(run) }
                }
                _ => {
                    finish(group.take(), &mut texts);
                    group = Some((cell.column, cell.column + 1, cell.text.to_string(), vec![run]));
                }
            }
        }
        finish(group, &mut texts);
        texts
    }

    fn shape_cell(&self, cell: &Cell, color: Hsla, window: &Window) -> Option<(Pixels, ShapedLine)> {
        if cell.text.trim().is_empty() {
            return None;
        }
        let text = window.text_system().shape_line(cell.text.clone(), self.size, &[self.run(cell, Some(color))], None);
        Some((px(self.centered(cell, &text)), text))
    }
}

/// Rounded, as backgrounds and the selection are in an editor (`BackgroundOutline`).
fn paint_rows(rows: &[Row], color: Hsla, line_height: f32, is_rounded: bool, window: &mut Window) {
    if !is_rounded {
        for row in rows {
            let corners = (point(px(row.left), px(row.top)), point(px(row.right), px(row.bottom)));
            window.paint_quad(fill(Bounds::from_corners(corners.0, corners.1), color));
        }
        return;
    }
    let mut path = gpui::PathBuilder::fill();
    let shapes = selection_outline::shapes(rows);
    for shape in &shapes {
        for segment in selection_outline::rounded(shape, selection_outline::corner_radius(line_height)) {
            match segment {
                Segment::Move((x, y)) => path.move_to(point(px(x), px(y))),
                Segment::Line((x, y)) => path.line_to(point(px(x), px(y))),
                Segment::Quad { to, control } => path.curve_to(point(px(to.0), px(to.1)), point(px(control.0), px(control.1))),
            }
        }
        path.close();
    }
    if !shapes.is_empty()
        && let Ok(path) = path.build()
    {
        window.paint_path(path, color);
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TerminalView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let (for_layout, for_paint) = (view.clone(), view);
        let text = canvas(
            move |bounds, window, cx| for_layout.update(cx, |this, cx| this.draw(bounds, window, cx)),
            move |bounds, picture, window, cx| for_paint.update(cx, |this, cx| this.paint(bounds, picture, window, cx)),
        );
        let search = self.search_component(self.width, cx);
        let hint = self.link_hint(cx);
        let tooltip = self.link_tooltip(self.view_origin);
        let cursor = match self.shown.state.mouse {
            _ if self.links.shows_hand() => CursorStyle::PointingHand,
            MouseTracking::None => CursorStyle::IBeam,
            _ => CursorStyle::Arrow,
        };
        let State { is_alternate, .. } = self.shown.state;
        div()
            .size_full()
            .relative()
            .bg(palette::hsla(self.palette.background))
            .on_action(cx.listener(|this, action: &PerformAction, window, cx| {
                if !this.perform(&action.id, window, cx) {
                    cx.propagate();
                }
            }))
            .child(
                div()
                    .id("terminal")
                    .size_full()
                    .key_context(keys::KEY_CONTEXT)
                    .track_focus(&self.focus_handle)
                    // `TerminalMouseEventsHandler`: the arrow while the program takes the mouse.
                    .cursor(cursor)
                    .on_modifiers_changed(
                        cx.listener(|this, event: &gpui::ModifiersChangedEvent, _, cx| this.hold_modifiers(event.modifiers, cx)),
                    )
                    .on_key_down(cx.listener(Self::key_down))
                    .on_mouse_down(Button::Left, cx.listener(Self::mouse_down))
                    .on_mouse_down(Button::Right, cx.listener(Self::mouse_down))
                    .on_mouse_down(Button::Middle, cx.listener(Self::mouse_down))
                    .on_mouse_move(cx.listener(|this, _, _, cx| this.scrollbar.update(cx, |bar, cx| bar.pane_mouse_moved(cx))))
                    .on_scroll(cx.listener(|this, event, _, cx| this.wheel(event, cx)))
                    .child(text.size_full()),
            )
            .children(self.error.clone().map(|error| {
                div()
                    .absolute()
                    .top(px(6.))
                    .left(px(6.))
                    .right(px(6.))
                    .text_color(cx.theme().color_or("Label.errorForeground", 0xE55765))
                    .child(error)
            }))
            .children((!is_alternate).then(|| scrollbar::overlay(&self.scrollbar, Axis::Vertical, false)))
            .children(tooltip)
            .children(hint)
            .children(search.map(|search| div().absolute().top_0().right_0().child(search)))
    }
}

/// Text of input methods and dead keys. Other keys go through `key_down`.
impl EntityInputHandler for TerminalView {
    fn text_for_range(&mut self, _: Range<usize>, _: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        None
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let end = self.composing.encode_utf16().count();
        Some(UTF16Selection { range: end..end, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.composing.is_empty()).then(|| 0..self.composing.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.composing.clear();
        cx.notify();
    }

    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.composing.clear();
        if !text.is_empty() {
            let event = jolt_terminal::KeyEvent::typed(jolt_terminal::Key::Unidentified, text);
            self.type_input(TerminalInput::Key(event), cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composing = text.into();
        cx.notify();
    }

    /// Where an input method shows its window.
    fn bounds_for_range(&mut self, _: Range<usize>, _: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let (content, cursor, grid) = (self.content(), self.shown.cursor(), self.grid);
        let row = content.screen_top + usize::from(cursor.row);
        let at = point(px(f32::from(cursor.column) * grid.cell_width), px(content.y(row) - self.scrolling.y));
        Some(Bounds::new(grid.bounds.origin + at, size(px(grid.cell_width), px(grid.line_height))))
    }

    fn character_index_for_point(&mut self, _: gpui::Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

#[cfg(test)]
mod tests {
    use jolt_terminal::CellRun;

    use super::*;

    #[test]
    fn a_click_passes_characters() {
        let line = Line { text: "$ a你b".into(), cells: vec![(3..6, CellRun::Wide)], ..Line::default() };
        // The cursor is at the end, in cell 6.
        assert_eq!([2, 3, 4, 5, 6, 9].map(|clicked| keys_between(&line, 6, clicked)), [-3, -2, -2, -1, 0, 0]);
        assert_eq!([2, 3, 4, 5, 6, 9].map(|clicked| keys_between(&line, 2, clicked)), [0, 1, 1, 2, 3, 3]);
    }
}
