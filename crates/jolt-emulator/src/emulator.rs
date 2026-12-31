// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/terminal/emulator/src/com/intellij/terminal/emulator/TerminalChangeTracking.kt
// - plugins/terminal/emulator/src/com/intellij/terminal/emulator/TerminalEmulator.kt
// - plugins/terminal/emulator/src/com/intellij/terminal/emulator/TerminalGrid.kt
// - plugins/terminal/emulator/src/com/intellij/terminal/emulator/impl/ghostty/GhosttyClipboardWrite.kt
// - plugins/terminal/emulator/src/com/intellij/terminal/emulator/impl/ghostty/GhosttyKittyGraphics.kt
// - plugins/terminal/emulator/src/com/intellij/terminal/emulator/impl/ghostty/GhosttySizeHandler.kt
// - plugins/terminal/emulator/src/com/intellij/terminal/emulator/impl/ghostty/GhosttyTerminalEmulator.kt
// - plugins/terminal/emulator/src/com/intellij/terminal/emulator/impl/ghostty/GhosttyXtversion.kt

use std::collections::HashMap;
use std::ffi::{c_int, c_void};
use std::fmt;
use std::mem::take;
use std::ptr::{NonNull, null, null_mut};

use crate::bindings::*;
use jolt_terminal::{
    CellSize, CellStyle, Color, Colors, Cursor, CursorLook, CursorShape, KeyEvent, Line, Modifiers, MouseAction, MouseEvent, MouseTracking,
    Progress, Rgb, Size, Underline,
};

/// The terminal name reported to programs (XTVERSION).
const NAME: &str = "Jolt";

/// The size limit for clipboard writes with the Kitty protocol (`MAX_KITTY_WRITE_BYTES`).
const MAX_COPIED: usize = 8 * 1024 * 1024;

/// A failed library call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Error {
    call: &'static str,
    result: c_int,
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "libghostty-vt: {} returned {}", self.call, self.result)
    }
}

impl std::error::Error for Error {}

fn check(call: &'static str, result: c_int) -> Result<(), Error> {
    if result == result::SUCCESS { Ok(()) } else { Err(Error { call, result }) }
}

/// Logs errors of calls that only fail for lack of memory or because of a bug.
fn expect(call: &'static str, result: c_int) {
    if let Err(error) = check(call, result) {
        log::error!("{error}");
    }
}

#[derive(Clone, Debug)]
pub struct Options {
    pub size: Size,
    pub cell: CellSize,
    /// The size limit of the scrollback.
    pub history_bytes: usize,
    /// The value of `TERM`, for programs that query it.
    pub term: String,
}

/// Side effects of program output, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// A reply to a query of the program, to be written to the PTY.
    Answer(Vec<u8>),
    Bell,
    /// The program sets the clipboard, or clears it if there is no text.
    Copy {
        to: Clipboard,
        text: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clipboard {
    Standard,
    /// The primary selection on Linux.
    Primary,
}

/// A row of the terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Screen(usize),
    /// 0 is the oldest row.
    History(usize),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub line: Line,
    /// Whether the line continues in the next row.
    pub is_wrapped: bool,
    /// The last column is unused because a wide character didn't fit.
    pub has_gap: bool,
}

/// Terminal modes that matter outside the emulator.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modes {
    pub mouse: MouseTracking,
    /// On the alternate screen, the wheel sends arrow keys (mode 1007).
    pub wheel_is_arrows: bool,
    pub wants_focus: bool,
    pub brackets_paste: bool,
    /// Synchronized output: the program is drawing, and the screen is incomplete (mode 2026).
    pub holds_screen: bool,
}

/// Changed screen rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScreenChange {
    Nothing,
    All,
    Rows(Vec<usize>),
}

/// A terminal emulator. It has no threads and no timers.
pub struct Emulator {
    terminal: Handle,
    /// The library's render state, used for change tracking.
    state: Handle,
    state_rows: Handle,
    key_encoder: Handle,
    key_event: Handle,
    mouse_encoder: Handle,
    mouse_event: Handle,
    /// The newest scrollback row at the last `mark_history`, or the top of the screen if there was none. The library keeps the reference
    /// up to date. IntelliJ also uses one to the top of the screen, but programs that insert rows there move it.
    marked: Handle,
    /// The oldest scrollback row at the last `mark_history`, to detect evictions.
    marked_oldest: Handle,
    /// The number of scrollback rows at the last `mark_history`.
    marked_len: usize,
    /// Written by the library's callbacks.
    heard: NonNull<Heard>,
}

// SAFETY: nothing of the library belongs to a thread, and all of it is only reached through this one owner.
unsafe impl Send for Emulator {}

struct Heard {
    events: Vec<Event>,
    progress: Option<Progress>,
    is_dark: Option<bool>,
    cell: CellSize,
    may_copy: bool,
}

impl Emulator {
    pub fn new(options: &Options) -> Result<Self, Error> {
        let heard = Heard { events: Vec::new(), progress: None, is_dark: None, cell: options.cell, may_copy: true };
        // If something fails, dropping this frees the rest. The library's free functions accept null.
        let mut this = Self {
            terminal: null_mut(),
            state: null_mut(),
            state_rows: null_mut(),
            key_encoder: null_mut(),
            key_event: null_mut(),
            mouse_encoder: null_mut(),
            mouse_event: null_mut(),
            marked: null_mut(),
            marked_oldest: null_mut(),
            marked_len: 0,
            heard: NonNull::from(Box::leak(Box::new(heard))),
        };
        let Size { columns, rows } = options.size;
        // SAFETY: each gets a place for its handle.
        unsafe {
            check("terminal_new", ghostty_terminal_new(null(), &mut this.terminal, columns.max(1), rows.max(1)))?;
            check("render_state_new", ghostty_render_state_new(null(), &mut this.state))?;
            check("row_iterator_new", ghostty_render_state_row_iterator_new(null(), &mut this.state_rows))?;
            check("key_encoder_new", ghostty_key_encoder_new(null(), &mut this.key_encoder))?;
            check("key_event_new", ghostty_key_event_new(null(), &mut this.key_event))?;
            check("mouse_encoder_new", ghostty_mouse_encoder_new(null(), &mut this.mouse_encoder))?;
            check("mouse_event_new", ghostty_mouse_event_new(null(), &mut this.mouse_event))?;
        }
        this.listen()?;
        // Jolt doesn't draw images or glyphs sent by programs. Without this, the library reports support for both.
        this.set(option::KITTY_IMAGE_STORAGE_LIMIT, &0_u64)?;
        this.set(option::GLYPH_PROTOCOL, &false)?;
        this.set(option::CLIPBOARD_WRITE_MAX_BYTES, &MAX_COPIED)?;
        this.set(option::SCROLLBACK_MAX_BYTES, &options.history_bytes)?;
        this.set(option::TERMINFO_NAME, &Text::from(options.term.as_str()))?;
        this.resize(options.size, options.cell)?;
        this.marked = this.track(this.newest())?;
        this.marked_oldest = this.track(this.newest())?;
        Ok(this)
    }

    fn listen(&mut self) -> Result<(), Error> {
        let set = |option: c_int, function: *const c_void| {
            // SAFETY: the function has the type that the option is for.
            check("terminal_set", unsafe { ghostty_terminal_set(self.terminal, option, function) })
        };
        set(option::USERDATA, self.heard.as_ptr().cast())?;
        set(option::WRITE_PTY, on_answer as WritePty as *const c_void)?;
        set(option::BELL, on_bell as Bell as *const c_void)?;
        set(option::XTVERSION, on_name as Name as *const c_void)?;
        set(option::SIZE, on_size as AskSize as *const c_void)?;
        set(option::COLOR_SCHEME, on_scheme as AskScheme as *const c_void)?;
        set(option::PROGRESS_REPORT, on_progress as ReportProgress as *const c_void)?;
        set(option::CLIPBOARD_WRITE, on_copy as WriteClipboard as *const c_void)
    }

    fn heard(&self) -> &Heard {
        // SAFETY: it lives as long as the emulator, and callbacks only come during calls that need `&mut self`.
        unsafe { self.heard.as_ref() }
    }

    fn heard_mut(&mut self) -> &mut Heard {
        // SAFETY: as in `heard`.
        unsafe { self.heard.as_mut() }
    }

    fn set<T>(&mut self, option: c_int, value: &T) -> Result<(), Error> {
        // SAFETY: the value has the type that the option is for, and the library copies it.
        check("terminal_set", unsafe { ghostty_terminal_set(self.terminal, option, (value as *const T).cast()) })
    }

    /// Reads a value of the terminal, if it has one.
    fn get<T>(&self, data: c_int, empty: T) -> Option<T> {
        let mut value = empty;
        // SAFETY: the value has the type of the data.
        let result = unsafe { ghostty_terminal_get(self.terminal, data, (&raw mut value).cast()) };
        (result == result::SUCCESS).then_some(value)
    }

    fn has_mode(&self, mode: u16) -> bool {
        self.get(data::MODE, Mode { mode, value: false }).is_some_and(|mode| mode.value)
    }

    /// Processes program output.
    pub fn write(&mut self, output: &[u8]) {
        // SAFETY: the library reads the bytes during the call.
        unsafe { ghostty_terminal_vt_write(self.terminal, output.as_ptr(), output.len()) }
    }

    /// Returns the events since the last call.
    pub fn take_events(&mut self) -> Vec<Event> {
        take(&mut self.heard_mut().events)
    }

    /// Resizes the terminal and wraps its lines at the new width.
    pub fn resize(&mut self, size: Size, cell: CellSize) -> Result<(), Error> {
        self.heard_mut().cell = cell;
        // SAFETY: the terminal is there.
        let result = unsafe { ghostty_terminal_resize(self.terminal, size.columns.max(1), size.rows.max(1), cell.width, cell.height) };
        check("terminal_resize", result)
    }

    /// Whether a taller screen takes rows back from the scrollback. Has to be off for ConPTY, which has no scrollback.
    pub fn take_rows_back(&mut self, takes: bool) {
        self.set(option::RESIZE_PULL_SCROLLBACK, &takes).unwrap_or_else(|error| log::error!("{error}"));
    }

    pub fn size(&self) -> Size {
        Size { columns: self.get(data::COLS, 0).unwrap_or(1), rows: self.get(data::ROWS, 0).unwrap_or(1) }
    }

    /// Allows or denies clipboard writes by programs. The Kitty protocol reports a denial to the program.
    pub fn allow_copying(&mut self, may_copy: bool) {
        self.heard_mut().may_copy = may_copy;
    }

    /// Sets the theme colors. Programs that enabled mode 2031 are notified when the theme changes between dark and light.
    pub fn set_colors(&mut self, colors: &Colors) {
        let rgb = |Rgb(red, green, blue): Rgb| [red, green, blue];
        // The library takes the whole palette.
        let mut palette = self.get(data::COLOR_PALETTE_DEFAULT, [[0_u8; 3]; 256]).unwrap_or([[0; 3]; 256]);
        for (slot, color) in palette.iter_mut().zip(colors.ansi) {
            *slot = rgb(color);
        }
        let results = [
            self.set(option::COLOR_FOREGROUND, &rgb(colors.foreground)),
            self.set(option::COLOR_BACKGROUND, &rgb(colors.background)),
            self.set(option::COLOR_PALETTE, &palette),
        ];
        for error in results.into_iter().filter_map(Result::err) {
            log::error!("{error}");
        }
        let before = self.heard_mut().is_dark.replace(colors.is_dark);
        if before.is_some_and(|before| before != colors.is_dark) && self.has_mode(mode::REPORT_COLOR_SCHEME) {
            let scheme = if colors.is_dark { scheme::DARK } else { scheme::LIGHT };
            // SAFETY: `encoded` gives a buffer with its length.
            let report = encoded("color_scheme_report_encode", |buffer, len, written| unsafe {
                ghostty_color_scheme_report_encode(scheme, buffer, len, written)
            });
            self.heard_mut().events.push(Event::Answer(report));
        }
    }

    /// Sets the default cursor, used until a program changes it.
    pub fn set_cursor_look(&mut self, look: CursorLook) {
        let shape = match look.shape {
            CursorShape::Block => cursor::BLOCK,
            CursorShape::Underline => cursor::UNDERLINE,
            CursorShape::Bar => cursor::BAR,
        };
        for result in [self.set(option::DEFAULT_CURSOR_STYLE, &shape), self.set(option::DEFAULT_CURSOR_BLINK, &look.blinks)] {
            result.unwrap_or_else(|error| log::error!("{error}"));
        }
    }

    /// The current palette, including changes by programs.
    pub fn palette(&self) -> Vec<Rgb> {
        let palette = self.get(data::COLOR_PALETTE, [[0_u8; 3]; 256]).unwrap_or([[0; 3]; 256]);
        palette.into_iter().map(|[red, green, blue]| Rgb(red, green, blue)).collect()
    }

    pub fn title(&self) -> String {
        // SAFETY: nothing changes the title while it is copied.
        self.get(data::TITLE, Text::NONE).map_or_else(String::new, |title| String::from_utf8_lossy(unsafe { title.bytes() }).into())
    }

    pub fn progress(&self) -> Option<Progress> {
        self.heard().progress
    }

    pub fn modes(&self) -> Modes {
        let mouse = [
            (mode::MOUSE_ANY, MouseTracking::Motion),
            (mode::MOUSE_BUTTON, MouseTracking::Drags),
            (mode::MOUSE_NORMAL, MouseTracking::Buttons),
            (mode::MOUSE_X10, MouseTracking::Presses),
        ];
        Modes {
            mouse: mouse.into_iter().find(|(mode, _)| self.has_mode(*mode)).map_or(MouseTracking::None, |(_, tracking)| tracking),
            wheel_is_arrows: self.has_mode(mode::ALTERNATE_SCROLL),
            wants_focus: self.has_mode(mode::FOCUS),
            brackets_paste: self.has_mode(mode::BRACKETED_PASTE),
            holds_screen: self.has_mode(mode::SYNCHRONIZED_OUTPUT),
        }
    }

    /// Whether the alternate screen is active.
    pub fn is_alternate(&self) -> bool {
        self.get(data::ACTIVE_SCREEN, 0 as c_int).is_some_and(|screen| screen == 1)
    }

    pub fn cursor(&self) -> Cursor {
        Cursor {
            column: self.get(data::CURSOR_X, 0_u16).unwrap_or_default(),
            row: self.get(data::CURSOR_Y, 0_u16).unwrap_or_default(),
            is_visible: self.get(data::CURSOR_VISIBLE, false).unwrap_or_default(),
        }
    }

    pub fn cursor_look(&mut self) -> CursorLook {
        self.update_state();
        let shape = match self.of_state(state::CURSOR_VISUAL_STYLE, cursor::BLOCK) {
            Some(cursor::BAR) => CursorShape::Bar,
            Some(cursor::UNDERLINE) => CursorShape::Underline,
            // The hollow one is for a window without the focus, which the emulator doesn't know about.
            _ => CursorShape::Block,
        };
        CursorLook { shape, blinks: self.of_state(state::CURSOR_BLINKING, false).unwrap_or_default() }
    }

    /// Updates the render state. Changes accumulate until `take_changes`.
    fn update_state(&mut self) -> bool {
        // SAFETY: both are there.
        unsafe { ghostty_render_state_update(self.state, self.terminal) == result::SUCCESS }
    }

    fn of_state<T>(&self, data: c_int, empty: T) -> Option<T> {
        let mut value = empty;
        // SAFETY: the value has the type of the data.
        let result = unsafe { ghostty_render_state_get(self.state, data, (&raw mut value).cast()) };
        (result == result::SUCCESS).then_some(value)
    }

    /// Returns the screen rows changed since the last call.
    pub fn take_changes(&mut self) -> ScreenChange {
        if !self.update_state() {
            return ScreenChange::All;
        }
        let Some(changes) = self.of_state(state::DIRTY, dirty::FULL) else { return ScreenChange::All };
        if changes == dirty::FALSE {
            return ScreenChange::Nothing;
        }
        // Also if all have changed, as otherwise the next call would name them again.
        let rows = self.take_changed_rows();
        let nothing = dirty::FALSE;
        // SAFETY: the value has the type of the option.
        unsafe { ghostty_render_state_set(self.state, state_option::DIRTY, (&raw const nothing).cast()) };
        match changes {
            dirty::FULL => ScreenChange::All,
            _ if rows.is_empty() => ScreenChange::Nothing,
            _ => ScreenChange::Rows(rows),
        }
    }

    fn take_changed_rows(&mut self) -> Vec<usize> {
        let (mut rows, unchanged) = (Vec::new(), false);
        // SAFETY: the iterator is there, and the values have the types of their data.
        unsafe {
            let given = (&raw mut self.state_rows).cast();
            if ghostty_render_state_get(self.state, state::ROW_ITERATOR, given) != result::SUCCESS {
                return rows;
            }
            let mut index = 0;
            while ghostty_render_state_row_iterator_next(self.state_rows) {
                let mut has_changed = false;
                ghostty_render_state_row_get(self.state_rows, state_row::DIRTY, (&raw mut has_changed).cast());
                if has_changed {
                    rows.push(index);
                    ghostty_render_state_row_set(self.state_rows, state_row_option::DIRTY, (&raw const unchanged).cast());
                }
                index += 1;
            }
        }
        rows
    }

    /// The number of scrollback rows.
    pub fn history_len(&self) -> usize {
        self.get(data::SCROLLBACK_ROWS, 0).unwrap_or_default()
    }

    /// Marks the end of the scrollback for `history_since_mark`. Must not be called on the alternate screen.
    pub fn mark_history(&mut self) {
        self.marked_len = self.history_len();
        let oldest = Self::point(if self.marked_len > 0 { Place::History(0) } else { Place::Screen(0) });
        for (tracked, point) in [(self.marked, self.newest()), (self.marked_oldest, oldest)] {
            // SAFETY: both are there.
            expect("tracked_grid_ref_set", unsafe { ghostty_tracked_grid_ref_set(tracked, self.terminal, point) });
        }
    }

    /// Whether scrollback rows were evicted or erased since the last mark.
    pub fn has_evicted(&self) -> bool {
        self.row_of(self.marked_oldest).is_none()
    }

    /// The current position of the row that was the newest of the scrollback at the last mark, counted from the oldest scrollback row.
    /// `None` if there was no scrollback, or if the row was evicted or erased.
    pub fn marked_row(&self) -> Option<usize> {
        self.row_of(self.marked).filter(|_| self.marked_len > 0)
    }

    /// The number of rows moved to the scrollback since the last mark. Negative if a taller screen took rows back. `None` if the marked
    /// row was evicted or erased. Must not be called on the alternate screen.
    pub fn history_since_mark(&self) -> Option<isize> {
        let (row, len) = (self.row_of(self.marked)?, self.history_len());
        if self.marked_len > 0 && row < len {
            return Some((len - 1 - row).cast_signed());
        }
        // The marked row is on the screen. A shrinking scrollback evicts nothing.
        Some(len.cast_signed() - self.marked_len.cast_signed())
    }

    /// The current row of a tracked reference, counted from the oldest scrollback row.
    fn row_of(&self, tracked: Handle) -> Option<usize> {
        let mut at = Coordinate::default();
        // SAFETY: the mark is there.
        let result = unsafe { ghostty_tracked_grid_ref_point(tracked, point::SCREEN, &mut at) };
        (result == result::SUCCESS).then_some(at.y as usize)
    }

    fn track(&self, point: Point) -> Result<Handle, Error> {
        let mut tracked = null_mut();
        // SAFETY: it gets a place for its handle.
        check("grid_ref_track", unsafe { ghostty_terminal_grid_ref_track(self.terminal, point, &mut tracked) })?;
        Ok(tracked)
    }

    /// The newest scrollback row, or the top of the screen if there is none.
    fn newest(&self) -> Point {
        Self::point(self.history_len().checked_sub(1).map_or(Place::Screen(0), Place::History))
    }

    fn point(place: Place) -> Point {
        let (tag, row) = match place {
            Place::Screen(row) => (point::ACTIVE, row),
            Place::History(row) => (point::HISTORY, row),
        };
        // All bytes of the union have a value.
        let mut value = PointValue { size: [0; 2] };
        value.coordinate = Coordinate { x: 0, y: u32::try_from(row).unwrap_or(u32::MAX) };
        Point { tag, value }
    }

    /// A reference to a cell, valid until the terminal changes. `None` if out of bounds.
    fn at(&self, place: Place, column: u16) -> Option<GridRef> {
        let mut point = Self::point(place);
        point.value.coordinate.x = column;
        let mut at = GridRef { node: null_mut(), x: 0, y: 0 };
        // SAFETY: the terminal is there.
        (unsafe { ghostty_terminal_grid_ref(self.terminal, point, &mut at) } == result::SUCCESS).then_some(at)
    }

    /// Whether the row is soft-wrapped.
    pub fn is_wrapped(&self, place: Place) -> bool {
        let (mut row, mut is_wrapped) = (0, false);
        if let Some(at) = self.at(place, 0) {
            // SAFETY: the terminal hasn't changed since `at`.
            unsafe {
                expect("grid_ref_row", ghostty_grid_ref_row(&at, &mut row));
                expect("row_get", ghostty_row_get(row, row::WRAP, (&raw mut is_wrapped).cast()));
            }
        }
        is_wrapped
    }

    /// Reads a row. Trailing empty cells are dropped unless the row is soft-wrapped. Empty cells with a style become spaces, and written
    /// spaces are kept (`TerminalRow.toStyledText`).
    pub fn row(&self, place: Place) -> Row {
        let (mut line, is_wrapped, mut has_gap) = (Line::default(), self.is_wrapped(place), false);
        // The numbers of styles are only valid in a part of the terminal, but a row is never in two.
        let (mut styles, mut empty) = (HashMap::new(), 0);
        let add_empty = |line: &mut Line, empty: &mut usize| {
            (0..take(empty)).for_each(|_| line.push(" ", 1, &CellStyle::default(), None));
        };
        for column in 0..self.size().columns {
            let Some(at) = self.at(place, column) else { break };
            let mut raw = 0;
            // SAFETY: the terminal hasn't changed since `at`.
            expect("grid_ref_cell", unsafe { ghostty_grid_ref_cell(&at, &mut raw) });
            // Most cells are nothing at all, which is zero.
            if raw == 0 {
                empty += 1;
                continue;
            }
            let columns = match of_cell(raw, cell::WIDE, 0 as c_int) {
                wide::SPACER_TAIL => continue,
                wide::SPACER_HEAD => {
                    has_gap = is_wrapped;
                    continue;
                }
                wide::WIDE => 2,
                _ => 1,
            };
            let content = of_cell(raw, cell::CONTENT_TAG, 0 as c_int);
            // A cell with only a background has it in place of a style.
            let filled = |background| CellStyle { background, ..CellStyle::default() };
            let style = match content {
                content::BG_COLOR_PALETTE => filled(Color::Palette(of_cell(raw, cell::COLOR_PALETTE, 0))),
                content::BG_COLOR_RGB => {
                    let [red, green, blue] = of_cell(raw, cell::COLOR_RGB, [0; 3]);
                    filled(Color::Rgb(Rgb(red, green, blue)))
                }
                _ => match of_cell(raw, cell::STYLE_ID, 0_u16) {
                    0 => CellStyle::default(),
                    id => *styles.entry(id).or_insert_with(|| style(&at)),
                },
            };
            let mut text = String::new();
            if content == content::CODEPOINT_GRAPHEME {
                text = graphemes(&at);
            } else if let Some(character) = char::from_u32(of_cell(raw, cell::CODEPOINT, 0_u32)).filter(|character| *character != '\0') {
                text.push(character);
            }
            if text.is_empty() && style == CellStyle::default() {
                empty += 1;
                continue;
            }
            add_empty(&mut line, &mut empty);
            let link = of_cell(raw, cell::HAS_HYPERLINK, false).then(|| link(&at)).filter(|link| !link.is_empty());
            line.push(if text.is_empty() { " " } else { &text }, columns, &style, link.as_deref());
        }
        if is_wrapped {
            add_empty(&mut line, &mut empty);
        }
        Row { line, is_wrapped, has_gap }
    }

    /// Encodes a key event as program input, depending on the current modes. Can be empty.
    pub fn encode_key(&mut self, event: &KeyEvent) -> Vec<u8> {
        let (encoder, to) = (self.key_encoder, self.key_event);
        // The library treats Alt as the Option key if it was built for macOS. Here the client decides this with `alt_types`, because the
        // keyboard can belong to another system. So the library gets the same event on all systems.
        let option = option_as_alt::TRUE;
        let mut event = event.clone();
        if event.modifiers.contains(Modifiers::ALT) && !event.text.is_empty() {
            if event.alt_types {
                event.modifiers = event.modifiers.without(Modifiers::ALT);
                event.consumed = event.consumed.without(Modifiers::ALT);
            } else if let Some(unshifted) = event.unshifted.filter(|_| event.text.len() > 1) {
                event.text = unshifted.into();
            }
        }
        // SAFETY: all are there, and the event borrows the text until the end of this function.
        unsafe {
            expect("key_event_set_action", ghostty_key_event_set_action(to, event.action as c_int));
            expect("key_event_set_key", ghostty_key_event_set_key(to, event.key as c_int));
            expect("key_event_set_mods", ghostty_key_event_set_mods(to, event.modifiers.bits()));
            expect("key_event_set_consumed_mods", ghostty_key_event_set_consumed_mods(to, event.consumed.bits()));
            expect("key_event_set_utf8", ghostty_key_event_set_utf8(to, event.text.as_str().into()));
            let unshifted = event.unshifted.map_or(0, u32::from);
            expect("key_event_set_unshifted", ghostty_key_event_set_unshifted_codepoint(to, unshifted));
            expect("key_event_set_composing", ghostty_key_event_set_composing(to, event.is_composing));
            expect("key_encoder_set_from_terminal", ghostty_key_encoder_set_from_terminal(encoder, self.terminal));
            // The call before has reset it.
            let set = ghostty_key_encoder_set(encoder, key_option::MACOS_OPTION_AS_ALT, (&raw const option).cast());
            expect("key_encoder_set", set);
            let bytes = encoded("key_encoder_encode", |buffer, len, written| ghostty_key_encoder_encode(encoder, to, buffer, len, written));
            expect("key_event_set_utf8", ghostty_key_event_set_utf8(to, Text::NONE));
            bytes
        }
    }

    /// Encodes a mouse event as program input. Empty if the program hasn't requested such events.
    pub fn encode_mouse(&mut self, event: &MouseEvent) -> Vec<u8> {
        let (encoder, to) = (self.mouse_encoder, self.mouse_event);
        let Size { columns, rows } = self.size();
        // The encoder takes pixels. With cells of one pixel, these are the cells.
        let size = MouseSize {
            size: size_of::<MouseSize>(),
            screen_width: columns.into(),
            screen_height: rows.into(),
            cell_width: 1,
            cell_height: 1,
            padding: [0; 4],
        };
        let is_held = event.button.is_some() && event.action != MouseAction::Release;
        // SAFETY: all are there, and the values have the types of their options.
        unsafe {
            expect("mouse_encoder_set_from_terminal", ghostty_mouse_encoder_set_from_terminal(encoder, self.terminal));
            expect("mouse_encoder_set", ghostty_mouse_encoder_set(encoder, mouse_option::SIZE, (&raw const size).cast()));
            let held = ghostty_mouse_encoder_set(encoder, mouse_option::ANY_BUTTON_PRESSED, (&raw const is_held).cast());
            expect("mouse_encoder_set", held);
            expect("mouse_event_set_action", ghostty_mouse_event_set_action(to, event.action as c_int));
            match event.button {
                Some(button) => expect("mouse_event_set_button", ghostty_mouse_event_set_button(to, button as c_int)),
                None => expect("mouse_event_clear_button", ghostty_mouse_event_clear_button(to)),
            }
            expect("mouse_event_set_mods", ghostty_mouse_event_set_mods(to, event.modifiers.bits()));
            let position = MousePosition { x: event.column.into(), y: event.row.into() };
            expect("mouse_event_set_position", ghostty_mouse_event_set_position(to, position));
            encoded("mouse_encoder_encode", |buffer, len, written| ghostty_mouse_encoder_encode(encoder, to, buffer, len, written))
        }
    }
}

impl Drop for Emulator {
    fn drop(&mut self) {
        // SAFETY: nothing is used afterwards. What the callbacks write into goes last.
        unsafe {
            for tracked in [self.marked, self.marked_oldest] {
                if !tracked.is_null() {
                    ghostty_tracked_grid_ref_free(tracked);
                }
            }
            ghostty_mouse_event_free(self.mouse_event);
            ghostty_mouse_encoder_free(self.mouse_encoder);
            ghostty_key_event_free(self.key_event);
            ghostty_key_encoder_free(self.key_encoder);
            ghostty_render_state_row_iterator_free(self.state_rows);
            ghostty_render_state_free(self.state);
            ghostty_terminal_free(self.terminal);
            drop(Box::from_raw(self.heard.as_ptr()));
        }
    }
}

fn of_cell<T>(cell: u64, data: c_int, empty: T) -> T {
    let mut value = empty;
    // SAFETY: the value has the type of the data.
    expect("cell_get", unsafe { ghostty_cell_get(cell, data, (&raw mut value).cast()) });
    value
}

fn style(at: &GridRef) -> CellStyle {
    let mut style = Style::default();
    // SAFETY: the terminal hasn't changed since `at`.
    expect("grid_ref_style", unsafe { ghostty_grid_ref_style(at, &mut style) });
    let color = |StyleColor { tag, value: [first, green, blue] }: StyleColor| match c_int::from(tag) {
        color::PALETTE => Color::Palette(first),
        color::RGB => Color::Rgb(Rgb(first, green, blue)),
        _ => Color::Default,
    };
    let has = |flag| style.flags & flag != 0;
    CellStyle {
        foreground: color(style.foreground),
        background: color(style.background),
        underline_color: color(style.underline),
        underline: match style.flags >> flag::UNDERLINE_SHIFT & flag::UNDERLINE_MASK {
            1 => Underline::Single,
            2 => Underline::Double,
            3 => Underline::Curly,
            4 => Underline::Dotted,
            5 => Underline::Dashed,
            _ => Underline::None,
        },
        bold: has(flag::BOLD),
        faint: has(flag::FAINT),
        italic: has(flag::ITALIC),
        blink: has(flag::BLINK),
        inverse: has(flag::INVERSE),
        hidden: has(flag::INVISIBLE),
        strikethrough: has(flag::STRIKETHROUGH),
        overline: has(flag::OVERLINE),
    }
}

fn graphemes(at: &GridRef) -> String {
    // SAFETY: the terminal hasn't changed since `at`.
    let codes = filled("grid_ref_graphemes", |buffer, len, written| unsafe { ghostty_grid_ref_graphemes(at, buffer, len, written) });
    codes.into_iter().filter_map(char::from_u32).collect()
}

fn link(at: &GridRef) -> String {
    // SAFETY: the terminal hasn't changed since `at`.
    let address =
        encoded("grid_ref_hyperlink_uri", |buffer, len, written| unsafe { ghostty_grid_ref_hyperlink_uri(at, buffer, len, written) });
    String::from_utf8_lossy(&address).into()
}

fn encoded(call: &'static str, write: impl FnMut(*mut u8, usize, *mut usize) -> c_int) -> Vec<u8> {
    filled(call, write)
}

/// Calls a function that writes into a buffer, again with a larger one if it returns OUT_OF_SPACE.
fn filled<T: Clone + Default>(call: &'static str, mut write: impl FnMut(*mut T, usize, *mut usize) -> c_int) -> Vec<T> {
    let mut buffer = vec![T::default(); 128];
    let mut written = 0;
    let mut result = write(buffer.as_mut_ptr(), buffer.len(), &mut written);
    if result == result::OUT_OF_SPACE {
        buffer.resize(written, T::default());
        result = write(buffer.as_mut_ptr(), buffer.len(), &mut written);
    }
    expect(call, result);
    buffer.truncate(if result == result::SUCCESS { written } else { 0 });
    buffer
}

// Callbacks of the library. They must not panic, because that would abort the process.

/// # Safety
///
/// Only for callbacks: `data` is the user data set in `listen`, and there is no other reference to it during a callback.
unsafe fn heard<'a>(data: *mut c_void) -> &'a mut Heard {
    unsafe { &mut *data.cast() }
}

extern "C" fn on_answer(_: Handle, data: *mut c_void, bytes: *const u8, len: usize) {
    if len > 0 && !bytes.is_null() {
        // SAFETY: the library lends the bytes for this call.
        let (heard, bytes) = unsafe { (heard(data), std::slice::from_raw_parts(bytes, len)) };
        match heard.events.last_mut() {
            Some(Event::Answer(answer)) => answer.extend_from_slice(bytes),
            _ => heard.events.push(Event::Answer(bytes.to_vec())),
        }
    }
}

extern "C" fn on_bell(_: Handle, data: *mut c_void) {
    // SAFETY: see `heard`.
    let events = unsafe { &mut heard(data).events };
    // Consecutive bells are merged.
    if events.last() != Some(&Event::Bell) {
        events.push(Event::Bell);
    }
}

extern "C" fn on_name(_: Handle, _: *mut c_void) -> Text {
    NAME.into()
}

extern "C" fn on_size(terminal: Handle, data: *mut c_void, out: *mut SizeReport) -> bool {
    let (mut columns, mut rows) = (0_u16, 0_u16);
    // SAFETY: the values have the types of their data, and the library lends `out` for this call.
    unsafe {
        let has_size = ghostty_terminal_get(terminal, data::COLS, (&raw mut columns).cast()) == result::SUCCESS
            && ghostty_terminal_get(terminal, data::ROWS, (&raw mut rows).cast()) == result::SUCCESS;
        let CellSize { width, height } = heard(data).cell;
        if has_size {
            out.write(SizeReport { rows, columns, cell_width: width, cell_height: height });
        }
        has_size
    }
}

extern "C" fn on_scheme(_: Handle, data: *mut c_void, out: *mut c_int) -> bool {
    // SAFETY: see `heard`. The library lends `out` for this call.
    unsafe {
        let Some(is_dark) = heard(data).is_dark else { return false };
        out.write(if is_dark { scheme::DARK } else { scheme::LIGHT });
    }
    true
}

extern "C" fn on_progress(_: Handle, data: *mut c_void, report: *const ProgressReport) {
    // SAFETY: see `heard`. The library lends the report for this call.
    let (heard, report) = unsafe { (heard(data), &*report) };
    let percent = u8::try_from(report.progress).ok().filter(|percent| *percent <= 100);
    heard.progress = match report.state {
        progress::REMOVE => None,
        progress::SET => Some(Progress::Normal(percent)),
        progress::ERROR => Some(Progress::Error(percent)),
        progress::INDETERMINATE => Some(Progress::Indeterminate),
        progress::PAUSE => Some(Progress::Paused(percent)),
        _ => return,
    };
}

extern "C" fn on_copy(_: Handle, data: *mut c_void, write: *const ClipboardWrite) {
    // SAFETY: see `heard`. The library lends the request for this call.
    unsafe {
        let (heard, request) = (heard(data), &*write);
        let result = match copied(heard.may_copy, request) {
            Ok(event) => {
                heard.events.push(event);
                clipboard_result::SUCCESS
            }
            Err(result) => result,
        };
        (request.reply)(write, &ClipboardReply { size: size_of::<ClipboardReply>(), result, remember: false });
    }
}

/// Accepts plain text only. Requests with other formats are rejected as a whole, because all formats would have to be copied together.
///
/// # Safety
///
/// The request must still be valid.
unsafe fn copied(may_copy: bool, request: &ClipboardWrite) -> Result<Event, c_int> {
    if !may_copy {
        return Err(clipboard_result::DENIED);
    }
    let to = match request.location {
        clipboard::STANDARD => Clipboard::Standard,
        clipboard::SELECTION | clipboard::PRIMARY => Clipboard::Primary,
        _ => return Err(clipboard_result::UNSUPPORTED),
    };
    let contents = match request.contents_len {
        // Nothing clears the clipboard.
        0 => return Ok(Event::Copy { to, text: None }),
        len => unsafe { std::slice::from_raw_parts(request.contents, len) },
    };
    let name = |content: &ClipboardContent| plain_name(unsafe { content.mime.bytes() });
    let plain = contents.iter().find(|content| name(content) == "text/plain").ok_or(clipboard_result::UNSUPPORTED)?;
    let bytes = unsafe { plain.data.bytes() };
    let same = |content: &ClipboardContent| PLAIN_TEXT.contains(&&*name(content)) && unsafe { content.data.bytes() } == bytes;
    if !contents.iter().all(same) {
        return Err(clipboard_result::UNSUPPORTED);
    }
    let text = str::from_utf8(bytes).map_err(|_| clipboard_result::INVALID_DATA)?;
    Ok(Event::Copy { to, text: Some(text.into()) })
}

/// Names of plain text formats, normalized by `plain_name` (`PLAIN_TEXT_NAMES`).
const PLAIN_TEXT: &[&str] = &["text/plain", "text/plain;charset=utf-8", "utf8_string", "text", "string"];

/// Lower case, without spaces around `;` and `=` (`normalizeName`).
fn plain_name(name: &[u8]) -> String {
    let name = String::from_utf8_lossy(name).to_lowercase();
    let without = |name: &str, separator: &str| name.split(separator).map(str::trim).collect::<Vec<_>>().join(separator);
    if name.contains([';', '=']) { without(&without(&name, ";"), "=") } else { name }
}
