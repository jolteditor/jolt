// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from
// plugins/terminal/frontend/src/com/intellij/terminal/frontend/session/ghostty/TerminalEmulatorOutputProjector.kt.

use std::collections::VecDeque;
use std::ops::{Deref, DerefMut, Range};
use std::sync::Arc;

use jolt_terminal::{Blocks, CellSize, CellStyle, Extent, Line, Position, Screen, Size, State};

use crate::marks::{Mark, Marks};
use crate::{Emulator, Error, Place, Row, ScreenChange};

/// Lines with more rows than this in the scrollback are split. Otherwise each update would read the whole line again, which is slow for
/// long output without line breaks.
const MOST_ROWS: u32 = 100;

/// An emulator with line numbers. IntelliJ restarts the numbers at 0 when the scrollback was cleared or replaced. Here numbers are not
/// reused, so clients can keep lines by number.
pub struct Contents {
    emulator: Emulator,
    history: History,
    /// The screen rows as last read.
    rows: Vec<Row>,
    /// Whether rows moved to or from the scrollback since the last snapshot.
    has_moved: bool,
    /// Whether `rows` are from the alternate screen.
    was_alternate: bool,
    /// The part of the top line that is above the screen, as last read.
    above: Above,
    marks: Marks,
    /// The commands of the shell. Without the shell integration, this stays a single block.
    blocks: Arc<Blocks>,
    folder: Option<String>,
    command: Option<String>,
}

#[derive(Default)]
struct Above {
    number: u64,
    rows: u32,
    /// `History::counts`. The rows are others after the width changed.
    counts: u32,
    line: Joined,
}

/// The rows of a line, joined so that `Line::rows` splits them at the same places.
#[derive(Clone, Default)]
struct Joined {
    line: Line,
    rows: u32,
    has_gap: bool,
}

impl Joined {
    fn add(&mut self, row: Row) {
        let mut add_space = || self.line.push(" ", 1, &CellStyle::default(), None);
        // The wide character after the gap can be erased, and so can a whole row.
        if self.has_gap && row.line.cells().next().is_none_or(|(_, columns)| columns < 2) {
            add_space();
        }
        if self.rows > 0 && row.line.text.is_empty() {
            add_space();
        }
        self.line.append(row.line);
        self.rows += 1;
        self.has_gap = row.has_gap;
    }
}

/// Line numbers and row counts of the scrollback. The text stays in the emulator.
#[derive(Default)]
struct History {
    first: u64,
    /// The number of scrollback rows of each line.
    rows: VecDeque<u32>,
    row_count: usize,
    /// Whether the last line continues on the screen.
    is_open: bool,
    /// Whether a line was split because of `MOST_ROWS`.
    has_cut: bool,
    columns: u16,
    /// Incremented by `count_again`.
    counts: u32,
    /// The lowest number of a line that was on the screen since the last snapshot.
    changed_from: u64,
    /// The size changed on the alternate screen.
    needs_count: bool,
    /// The next number for lines that can't be matched to earlier ones.
    unused: u64,
}

impl Deref for Contents {
    type Target = Emulator;

    fn deref(&self) -> &Emulator {
        &self.emulator
    }
}

impl DerefMut for Contents {
    fn deref_mut(&mut self) -> &mut Emulator {
        &mut self.emulator
    }
}

impl Contents {
    pub fn new(mut emulator: Emulator) -> Self {
        emulator.mark_history();
        let history = History { columns: emulator.size().columns, ..History::default() };
        Self {
            emulator,
            history,
            rows: Vec::new(),
            has_moved: false,
            was_alternate: false,
            above: Above::default(),
            marks: Marks::default(),
            blocks: Arc::default(),
            folder: None,
            command: None,
        }
    }

    /// The working directory of the shell after its last command.
    pub fn folder(&self) -> Option<&str> {
        self.folder.as_deref()
    }

    /// The command that runs, if the shell integration reports it.
    pub fn command(&self) -> Option<&str> {
        self.command.as_deref()
    }

    /// Processes program output and the marks of the shell in it.
    pub fn write(&mut self, mut output: &[u8]) {
        // The cursor is where the mark is if the output is split there.
        while let Some((end, mark)) = self.marks.next(output) {
            self.emulator.write(&output[..end]);
            output = &output[end..];
            if let Some(mark) = mark {
                self.follow_shell(mark);
            }
        }
        self.emulator.write(output);
    }

    /// Ported from `TerminalShellIntegrationImpl`.
    fn follow_shell(&mut self, mark: Mark) {
        match mark {
            Mark::Initialized { folder } => self.folder = folder.or(self.folder.take()),
            Mark::CommandStarted { command } => {
                self.command = command;
                Arc::make_mut(&mut self.blocks).active_mut().is_started = true;
            }
            Mark::CommandFinished { exit_code, folder } => {
                self.folder = folder.or(self.folder.take());
                self.command = None;
                if self.blocks.active().is_started {
                    Arc::make_mut(&mut self.blocks).active_mut().exit_code = Some(exit_code);
                }
            }
            Mark::PromptStarted | Mark::PromptFinished if self.emulator.is_alternate() => {}
            Mark::PromptStarted => {
                let line = self.position().line;
                Arc::make_mut(&mut self.blocks).start(line);
            }
            Mark::PromptFinished => {
                let position = self.position();
                Arc::make_mut(&mut self.blocks).active_mut().command = Some(position);
            }
        }
    }

    /// The position of the cursor on the main screen.
    fn position(&mut self) -> Position {
        self.has_moved |= self.history.follow(&mut self.emulator);
        let cursor = self.emulator.cursor();
        let (mut line, mut rows) = (self.history.top(), self.history.rows_above());
        for row in 0..cursor.row {
            if self.emulator.is_wrapped(Place::Screen(row.into())) {
                rows += 1;
            } else {
                (line, rows) = (line + 1, 0);
            }
        }
        Position { line, cell: rows * u32::from(self.emulator.size().columns) + u32::from(cursor.column) }
    }

    /// See `Emulator::resize`.
    pub fn resize(&mut self, size: Size, cell: CellSize) -> Result<(), Error> {
        let is_alternate = self.emulator.is_alternate();
        if !is_alternate {
            self.history.follow(&mut self.emulator);
        }
        self.emulator.resize(size, cell)?;
        // Otherwise more output could hide that rows were taken back.
        if is_alternate {
            self.history.needs_count = true;
            self.history.changed_from = self.history.changed_from.min(self.history.top().saturating_sub(size.rows.into()));
        } else {
            self.has_moved |= self.history.follow(&mut self.emulator);
        }
        Ok(())
    }

    /// Reads the changed rows and returns the current screen.
    pub fn screen(&mut self) -> Screen {
        let is_alternate = self.emulator.is_alternate();
        let (is_same_screen, was_alternate) = (is_alternate == self.was_alternate, is_alternate);
        self.was_alternate = was_alternate;
        if !is_alternate {
            self.has_moved |= self.history.follow(&mut self.emulator);
        }
        let has_moved = std::mem::take(&mut self.has_moved);
        self.read_screen(is_same_screen && !has_moved);

        let (mut extent, mut changed_from) = (Extent::default(), 0);
        let mut line = Joined::default();
        if !is_alternate {
            extent = Extent { first: self.history.first, top: self.history.top(), rows_above: self.history.rows_above(), end: 0 };
            changed_from = std::mem::replace(&mut self.history.changed_from, extent.top).min(extent.top);
            line = self.read_above();
        }
        let cursor = self.emulator.cursor();
        let (mut lines, mut len) = (Vec::new(), 0);
        for (index, row) in self.rows.iter().enumerate() {
            line.add(row.clone());
            if !row.line.text.is_empty() || usize::from(cursor.row) >= index {
                len = lines.len() + 1;
            }
            if !row.is_wrapped {
                lines.push(Arc::new(std::mem::take(&mut line).line));
            }
        }
        if line.rows > 0 {
            lines.push(Arc::new(line.line));
        }
        lines.truncate(len);
        extent.end = extent.top + lines.len() as u64;
        if !is_alternate {
            self.history.unused = self.history.unused.max(extent.end + 1);
            if self.blocks.needs_trim(extent.first, extent.end) {
                Arc::make_mut(&mut self.blocks).trim(extent.first, extent.end);
            }
        }

        let (size, modes) = (self.emulator.size(), self.emulator.modes());
        let state = State {
            size,
            is_alternate,
            title: self.emulator.title(),
            progress: self.emulator.progress(),
            cursor: self.emulator.cursor_look(),
            mouse: modes.mouse,
            wheel_is_arrows: modes.wheel_is_arrows,
            name: String::new(),
            hides_typing: false,
            runs_program: false,
        };
        Screen { state, extent, changed_from, cursor, lines, blocks: self.blocks.clone() }
    }

    fn read_screen(&mut self, is_same: bool) {
        let count = usize::from(self.emulator.size().rows);
        // Always called, because it resets the change tracking.
        let changed = match self.emulator.take_changes() {
            ScreenChange::Rows(rows) if is_same => rows,
            ScreenChange::Nothing if is_same => Vec::new(),
            _ => (0..count).collect(),
        };
        self.rows.resize_with(count, Default::default);
        let mut changed = changed.into_iter().peekable();
        for (index, row) in self.rows.iter_mut().enumerate() {
            // The library doesn't report rows where only the wrap flag changed, or where the wide character after a gap was overwritten.
            let has_changed =
                changed.next_if_eq(&index).is_some() || row.has_gap || row.is_wrapped != self.emulator.is_wrapped(Place::Screen(index));
            if has_changed {
                *row = self.emulator.row(Place::Screen(index));
            }
        }
    }

    /// Returns the part of the top line that is above the screen.
    fn read_above(&mut self) -> Joined {
        let (number, rows, counts) = (self.history.top(), self.history.rows_above(), self.history.counts);
        let above = &mut self.above;
        if (above.number, above.counts) != (number, counts) || above.rows > rows {
            *above = Above { number, counts, ..Above::default() };
        }
        for row in above.rows..rows {
            above.line.add(self.emulator.row(Place::History(self.history.row_count - (rows - row) as usize)));
        }
        above.rows = rows;
        above.line.clone()
    }

    /// Reads scrollback lines, numbered as in the last call of `screen`.
    pub fn read(&self, wanted: Range<u64>) -> Vec<Arc<Line>> {
        let before = wanted.start.saturating_sub(self.history.first) as usize;
        let mut row: usize = self.history.rows.iter().take(before).map(|rows| *rows as usize).sum();
        let count = wanted.end.min(self.history.top()).saturating_sub(wanted.start) as usize;
        let read = |rows: &u32| {
            let mut joined = Joined::default();
            for row in row..row + *rows as usize {
                let row = self.emulator.row(Place::History(row));
                let is_wrapped = row.is_wrapped;
                joined.add(row);
                joined.line.goes_on = is_wrapped;
            }
            row += *rows as usize;
            Arc::new(joined.line)
        };
        self.history.rows.iter().skip(before).take(count).map(read).collect()
    }
}

impl History {
    fn top(&self) -> u64 {
        self.first + self.rows.len() as u64 - u64::from(self.is_open)
    }

    fn rows_above(&self) -> u32 {
        self.rows.back().filter(|_| self.is_open).copied().unwrap_or(0)
    }

    /// Updates the row counts for rows moved to or from the scrollback. Returns whether there were any.
    fn follow(&mut self, emulator: &mut Emulator) -> bool {
        let passed = if emulator.size().columns == self.columns && !self.needs_count { emulator.history_since_mark() } else { None };
        match passed {
            Some(0) => return false,
            Some(passed) if passed > 0 => {
                let count = emulator.history_len();
                for row in count - passed.unsigned_abs()..count {
                    self.add(emulator.is_wrapped(Place::History(row)));
                }
                self.drop_oldest(self.row_count - count);
            }
            Some(passed) => self.take_back(passed.unsigned_abs()),
            None => self.count_again(emulator),
        }
        self.changed_from = self.changed_from.min(self.top());
        emulator.mark_history();
        true
    }

    fn add(&mut self, goes_on: bool) {
        match self.rows.back_mut().filter(|_| self.is_open) {
            Some(last) => *last += 1,
            None => self.rows.push_back(1),
        }
        self.row_count += 1;
        let is_cut = goes_on && self.rows.back() == Some(&MOST_ROWS);
        self.has_cut |= is_cut;
        self.is_open = goes_on && !is_cut;
    }

    fn drop_oldest(&mut self, mut count: usize) {
        self.row_count -= count;
        while count > 0
            && let Some(rows) = self.rows.front_mut()
        {
            let dropped = count.min(*rows as usize);
            count -= dropped;
            *rows -= dropped as u32;
            if *rows == 0 {
                self.rows.pop_front();
                self.first += 1;
            }
        }
        self.is_open &= !self.rows.is_empty();
    }

    /// Removes the newest rows, which a taller screen took back.
    fn take_back(&mut self, mut count: usize) {
        self.row_count -= count;
        while count > 0
            && let Some(rows) = self.rows.back_mut()
        {
            let taken = count.min(*rows as usize);
            count -= taken;
            *rows -= taken as u32;
            self.is_open = *rows > 0;
            if *rows == 0 {
                self.rows.pop_back();
            }
        }
    }

    /// Counts all rows again, after the width changed or the marked rows are gone. The lines keep their numbers if the marked row still exists.
    fn count_again(&mut self, emulator: &Emulator) {
        let is_known = !self.has_cut && emulator.history_since_mark().is_some();
        // The line of the marked row, counted from the first.
        let (first, before) = (self.first, (self.rows.len() as u64).saturating_sub(1));
        *self = Self {
            columns: emulator.size().columns,
            unused: self.unused,
            counts: self.counts + 1,
            changed_from: self.changed_from,
            ..Self::default()
        };
        (0..emulator.history_len()).for_each(|row| self.add(emulator.is_wrapped(Place::History(row))));
        let known = match emulator.marked_row() {
            _ if !is_known || self.has_cut => None,
            None => Some(first),
            // Wrapping can merge an empty line into another one, if programs have erased parts of wrapped lines. Then all numbers would be
            // off. After an eviction this can't be checked.
            Some(row) => (first + before).checked_sub(self.index_of(row, emulator)).filter(|now| *now == first || emulator.has_evicted()),
        };
        self.first = known.unwrap_or(self.unused);
    }

    /// The line of a row, counted from the first line.
    fn index_of(&self, row: usize, emulator: &Emulator) -> u64 {
        let mut end = 0;
        let in_history = self.rows.iter().position(|rows| {
            end += *rows as usize;
            row < end
        });
        in_history.map_or_else(
            || {
                let above = 0..row - self.row_count;
                self.top() + above.filter(|row| !emulator.is_wrapped(Place::Screen(*row))).count() as u64
            },
            |index| index as u64,
        )
    }
}
