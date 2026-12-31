//! Incremental screen updates: `Viewer` computes them on the worker's side, `Shown` applies them on the client.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ops::Range;
use std::sync::Arc;

use crate::predictions::Predictions;
use crate::{Blocks, Cursor, CursorLook, Found, Line, MouseTracking, NewBlocks, Progress, Size};

/// The number of scrollback lines sent without a request.
const LINES_ABOVE: u64 = 1000;

/// The maximum number of scrollback lines per update. Limits the delay for the next update, which may contain the echo of a key.
const LINES_AT_ONCE: u64 = 200;

/// A `Moved` run doesn't start at lines of up to this many bytes.
const SHORT: usize = 8;

/// Terminal state that rarely changes. Sent as a whole.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub size: Size,
    /// The alternate screen is active, as in vim and less. Its lines are numbered from 0, and it has no scrollback.
    pub is_alternate: bool,
    pub title: String,
    /// The name that the user gave the terminal, or an empty one.
    pub name: String,
    pub progress: Option<Progress>,
    pub cursor: CursorLook,
    /// Mouse events requested by the program.
    pub mouse: MouseTracking,
    /// On the alternate screen, the wheel sends arrow keys (mode 1007).
    pub wheel_is_arrows: bool,
    /// Echo is turned off, as for passwords.
    pub hides_typing: bool,
    /// The shell runs a program in the foreground.
    pub runs_program: bool,
}

/// Line numbers of the scrollback and the screen. Numbers are not reused, except on the alternate screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Extent {
    /// The oldest line in the scrollback.
    pub first: u64,
    /// The line at the top of the screen.
    pub top: u64,
    /// The number of rows of the top line that are above the screen.
    pub rows_above: u32,
    /// One after the last line that has text or the cursor.
    pub end: u64,
}

/// A snapshot of the screen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Screen {
    pub state: State,
    pub extent: Extent,
    /// Lines with lower numbers are the same as in the previous snapshot. A taller screen can take back lines from the scrollback, which
    /// then can change.
    pub changed_from: u64,
    pub cursor: Cursor,
    /// The lines from `extent.top` to `extent.end`.
    pub lines: Vec<Arc<Line>>,
    /// Of the main screen.
    pub blocks: Arc<Blocks>,
}

/// The changes since the previous update. Fields that are `None` are unchanged.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Update {
    pub state: Option<State>,
    pub extent: Option<Extent>,
    pub cursor: Option<Cursor>,
    /// Lines that were skipped because of too much output. The client has to discard its older versions of them.
    pub skipped: Option<Range<u64>>,
    /// Applied before `changes`, all at once.
    pub moved: Vec<Moved>,
    pub changes: Vec<Change>,
    /// Applied after blocks were removed with their lines, see `Blocks::trim`.
    pub blocks: Option<NewBlocks>,
    /// Results of the client's search. `Shown` doesn't have them.
    pub found: Option<Found>,
}

/// Copies `count` lines, with their contents before the update.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Moved {
    pub from: u64,
    pub to: u64,
    pub count: u64,
}

/// Replaces a line, or the part of it between an unchanged prefix and suffix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub number: u64,
    /// The lengths of the unchanged prefix and suffix in bytes. If both are 0, the client need not have the old line.
    pub start: usize,
    pub end: usize,
    pub middle: Line,
}

impl Update {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Keeps track of what one client has received, and computes its updates.
#[derive(Debug, Default)]
pub struct Viewer {
    /// The main and the alternate screen are tracked separately.
    main: Sent,
    alternate: Sent,
    state: Option<State>,
    cursor: Option<Cursor>,
    blocks: Arc<Blocks>,
    /// The lowest `Screen::changed_from` since the last update.
    changed_from: Option<u64>,
    /// Requested scrollback lines.
    wanted: VecDeque<Range<u64>>,
}

#[derive(Debug, Default)]
struct Sent {
    extent: Extent,
    lines: Vec<Arc<Line>>,
    /// The client has all lines from here to `extent.top`.
    from: u64,
}

impl Viewer {
    /// Requests scrollback lines.
    pub fn want(&mut self, lines: Range<u64>) {
        self.wanted.push_back(lines);
    }

    /// Has to be called for each snapshot that isn't passed to `update`.
    pub fn skip(&mut self, now: &Screen) {
        if !now.state.is_alternate {
            self.changed_from = Some(self.changed_from.map_or(now.changed_from, |from| from.min(now.changed_from)));
        }
    }

    /// Computes the next update. `read` returns scrollback lines by number.
    pub fn update(&mut self, now: &Screen, mut read: impl FnMut(Range<u64>) -> Vec<Arc<Line>>) -> Update {
        self.skip(now);
        let mut update = Update::default();
        let is_alternate = now.state.is_alternate;
        if self.state.as_ref() != Some(&now.state) {
            // The client discards the alternate screen when switching.
            if self.state.as_ref().is_some_and(|before| before.is_alternate != is_alternate) {
                self.alternate = Sent::default();
            }
            self.state = Some(now.state.clone());
            update.state = self.state.clone();
        }
        if self.cursor != Some(now.cursor) {
            self.cursor = Some(now.cursor);
            update.cursor = self.cursor;
        }
        let sent = if is_alternate { &mut self.alternate } else { &mut self.main };
        let Extent { first, top, .. } = now.extent;
        if sent.extent != now.extent {
            update.extent = Some(now.extent);
        }

        // Lines that scrolled off the screen since the last update.
        let changed_from = self.changed_from.take_if(|_| !is_alternate).unwrap_or(u64::MAX);
        let start = sent.extent.top.min(changed_from).max(first);
        let passed = top.saturating_sub(start);
        update.skipped = Some(start..top).filter(|_| passed > LINES_AT_ONCE);
        let mut lines = Vec::new();
        if update.skipped.is_none() && passed > 0 {
            lines.extend((start..).zip(read(start..top)));
        }
        lines.extend((top..).zip(now.lines.iter().cloned()));
        sent.compare(&lines, &mut update);
        sent.from = if update.skipped.is_some() { top } else { sent.from.max(first).min(top) };

        if !is_alternate {
            if !Arc::ptr_eq(&self.blocks, &now.blocks) {
                // As on the client.
                let mut before = (*self.blocks).clone();
                before.trim(first, u64::MAX);
                update.blocks = now.blocks.changes_since(&before);
                self.blocks = now.blocks.clone();
            }
            let mut left = LINES_AT_ONCE.saturating_sub(passed);
            let mut add = |range: Range<u64>| {
                let whole = |(number, line): (u64, Arc<Line>)| Change { number, start: 0, end: 0, middle: (*line).clone() };
                update.changes.extend((range.start..).zip(read(range)).map(whole));
            };
            while left > 0
                && let Some(wanted) = self.wanted.pop_front()
            {
                // Newest first. Lines on the screen have been sent above.
                let wanted = wanted.start.max(first)..wanted.end.min(top);
                let now = wanted.end.saturating_sub(left).max(wanted.start)..wanted.end;
                if now.is_empty() {
                    continue;
                }
                left -= now.end - now.start;
                if wanted.start < now.start {
                    self.wanted.push_front(wanted.start..now.start);
                }
                add(now);
            }
            // Fill up the scrollback while there is no output.
            if passed == 0 && left > 0 && sent.is_short(&now.extent) {
                let from = sent.from.saturating_sub(left).max(first).max(top.saturating_sub(LINES_ABOVE));
                add(from..sent.from);
                sent.from = from;
            }
        }
        sent.extent = now.extent;
        sent.lines.clone_from(&now.lines);
        update
    }

    /// Whether another update is needed even without new output.
    pub fn has_more(&self) -> bool {
        let is_alternate = self.state.as_ref().is_some_and(|state| state.is_alternate);
        !is_alternate && (!self.wanted.is_empty() || self.main.is_short(&self.main.extent))
    }
}

impl Sent {
    fn is_short(&self, now: &Extent) -> bool {
        self.from > now.first && now.top - self.from.min(now.top) < LINES_ABOVE
    }

    fn compare(&self, lines: &[(u64, Arc<Line>)], update: &mut Update) {
        let before = |number: u64| number.checked_sub(self.extent.top).and_then(|index| self.lines.get(index as usize));
        let mut places = HashMap::new();
        let changed: Vec<_> = lines.iter().filter(|(number, line)| before(*number) != Some(line)).collect();
        if changed.len() > 1 {
            places.extend((self.extent.top..).zip(&self.lines).map(|(number, line)| (line, number)));
        }
        for (number, line) in changed {
            let difference = before(*number).map(|before| line.difference(before));
            let (start, end, middle) = difference.unwrap_or_else(|| (0, 0, (**line).clone()));
            // Prefer extending the last run over another line with the same text.
            let next = update.moved.last().filter(|last| last.to + last.count == *number).map(|last| last.from + last.count);
            let from = next.filter(|next| before(*next) == Some(line));
            if from.is_some() {
                update.moved.last_mut().expect("the last run").count += 1;
                continue;
            }
            if let Some(from) = places.get(line).copied().filter(|_| line.text.len() > SHORT) {
                update.moved.push(Moved { from, to: *number, count: 1 });
                continue;
            }
            update.changes.push(Change { number: *number, start, end, middle });
        }
    }
}

/// The client's copy of a terminal's lines and state.
#[derive(Clone, Debug, Default)]
pub struct Shown {
    pub state: State,
    /// The received one.
    pub(crate) cursor: Cursor,
    /// Of the main screen.
    pub blocks: Blocks,
    main: Lines,
    alternate: Lines,
    pub(crate) predictions: Predictions,
}

#[derive(Clone, Debug, Default)]
struct Lines {
    extent: Extent,
    /// Scrollback lines can be missing.
    lines: BTreeMap<u64, Arc<Line>>,
}

/// The update refers to lines or offsets that the client doesn't have. The terminal has to be subscribed to again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unfit;

impl Shown {
    fn lines(&self) -> &Lines {
        if self.state.is_alternate { &self.alternate } else { &self.main }
    }

    pub fn extent(&self) -> Extent {
        self.lines().extent
    }

    pub(crate) fn received_line(&self, number: u64) -> Option<&Arc<Line>> {
        self.lines().lines.get(&number)
    }

    /// The missing lines in this range, to be requested with `Viewer::want`.
    pub fn missing(&self, wanted: Range<u64>) -> Option<Range<u64>> {
        let Lines { extent, lines } = self.lines();
        let mut missing = (wanted.start.max(extent.first)..wanted.end.min(extent.end)).filter(|number| !lines.contains_key(number));
        let first = missing.next()?;
        Some(first..missing.next_back().unwrap_or(first) + 1)
    }

    pub fn apply(&mut self, update: Update) -> Result<(), Unfit> {
        if let Some(state) = update.state {
            if state.is_alternate != self.state.is_alternate {
                self.alternate = Lines::default();
            }
            self.state = state;
        }
        self.cursor = update.cursor.unwrap_or(self.cursor);
        let Lines { extent, lines } = if self.state.is_alternate { &mut self.alternate } else { &mut self.main };

        let mut moved = Vec::new();
        for Moved { from, to, count } in update.moved {
            // Limited in case the update is invalid.
            for offset in 0..count.min(lines.len() as u64) {
                let line = from.checked_add(offset).and_then(|from| lines.get(&from)).ok_or(Unfit)?;
                moved.push((to.checked_add(offset).ok_or(Unfit)?, line.clone()));
            }
        }
        let mut changed = Vec::new();
        for Change { number, start, end, middle } in update.changes {
            let mut line = Line::default();
            if start == 0 && end == 0 {
                line = middle;
            } else {
                let before = lines.get(&number).ok_or(Unfit)?;
                let kept = before.text.len().checked_sub(end).ok_or(Unfit)?;
                let goes_on = middle.goes_on;
                line.append(before.part(0..start).ok_or(Unfit)?);
                line.append(middle);
                line.append(before.part(kept..before.text.len()).ok_or(Unfit)?);
                line.goes_on = goes_on;
            }
            changed.push((number, Arc::new(line)));
        }
        if let Some(skipped) = update.skipped {
            let mut after = lines.split_off(&skipped.start);
            lines.extend(after.split_off(&skipped.end));
        }
        lines.extend(moved);
        lines.extend(changed);
        if let Some(now) = update.extent {
            *extent = now;
            lines.split_off(&now.end);
            *lines = lines.split_off(&now.first);
            if !self.state.is_alternate {
                self.blocks.trim(now.first, u64::MAX);
            }
        }
        if let Some(blocks) = update.blocks {
            self.blocks = self.blocks.with(blocks).ok_or(Unfit)?;
        }
        Ok(())
    }
}
