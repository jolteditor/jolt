// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/terminal/frontend/src/com/intellij/terminal/frontend/view/typeahead/TerminalTypeAheadOutputModelControllerV2.kt
// - plugins/terminal/frontend/src/com/intellij/terminal/frontend/view/typeahead/TerminalTypeAheadSession.kt
// - plugins/terminal/frontend/src/com/intellij/terminal/frontend/view/typeahead/TerminalTypingPrediction.kt
// - plugins/terminal/frontend/src/com/intellij/terminal/frontend/view/typeahead/TerminalBackspacePrediction.kt

//! Local echo: on slow connections, letters typed in a shell's command line show before the shell has answered.
//!
//! IntelliJ changes the lines and restores them after a wrong prediction. Here the predicted line is separate from the received ones and
//! covers one of them, so that a wrong one only has to be dropped.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::{CellStyle, Cursor, Line, Shown};

/// `PREDICTION_TIMEOUT_MS`, in addition to the usual delay.
const TIMEOUT: Duration = Duration::from_millis(500);
/// A later answer isn't used to measure the delay.
const LONGEST_DELAY: Duration = Duration::from_secs(5);
/// Shorter delays aren't noticed while typing. VS Code has the same value (`terminal.integrated.localEchoLatencyThreshold`).
const NOTICEABLE_DELAY: Duration = Duration::from_millis(30);
/// The number of delays of which the median is used.
const DELAYS: usize = 5;

/// What was typed in the terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Typed<'a> {
    Text(&'a str),
    Backspace,
    /// Any other key, with an effect that isn't predicted.
    Other,
}

/// A typed key that the shell hasn't answered.
#[derive(Clone, Debug)]
struct Step {
    /// The line up to the cursor after the key, if it is predicted.
    text: Option<String>,
    at: Instant,
}

#[derive(Clone, Debug)]
struct Predicted {
    number: u64,
    line: Arc<Line>,
    cursor: Cursor,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Predictions {
    /// The line with the cursor, while the user types a command.
    line: Option<u64>,
    /// The cursor came to this line only just. The shell can still be writing its prompt.
    quiet_until: Option<Instant>,
    /// The line up to the cursor before the first step.
    before: String,
    steps: VecDeque<Step>,
    shown: Option<Predicted>,
    /// The last prediction was wrong. The next ones only show after a right one.
    is_doubtful: bool,
    /// Between the last keys and their answers.
    delays: VecDeque<Duration>,
}

/// The cursor in the received lines.
struct Place<'a> {
    number: u64,
    line: &'a Arc<Line>,
    /// The row of the line.
    row: usize,
    /// The line up to the cursor. Behind the end of the line, it is filled up with spaces.
    text: String,
}

/// The line up to a cell.
fn text_to(line: &Line, from: usize, columns: usize) -> String {
    let (mut end, mut used) = (from, 0);
    for (range, width) in line.cells().skip_while(|(range, _)| range.start < from) {
        if used >= columns {
            break;
        }
        used += usize::from(width);
        end = range.end;
    }
    line.text[..end].to_owned() + &" ".repeat(columns.saturating_sub(used))
}

/// Whether a character takes one cell in every terminal.
fn is_simple(character: char) -> bool {
    matches!(character, ' '..='~' | '\u{A1}'..='\u{2FF}' | '\u{370}'..='\u{482}' | '\u{48A}'..='\u{52F}') && character != '\u{AD}'
}

/// `predictTextStyleForTypingAt`: a letter or a digit has the style of the one before it.
fn style_at_end(line: &Line) -> CellStyle {
    let end = line.text.len();
    let follows_word = line.text.chars().next_back().is_some_and(char::is_alphanumeric);
    let style = line.styles.iter().rfind(|(range, _)| range.end == end).filter(|_| follows_word);
    style.map(|(_, style)| *style).unwrap_or_default()
}

impl Predictions {
    fn clear(&mut self) {
        self.steps.clear();
        self.shown = None;
    }

    fn delay(&self) -> Option<Duration> {
        let mut delays: Vec<_> = self.delays.iter().copied().collect();
        delays.sort_unstable();
        delays.get(delays.len() / 2).copied()
    }

    fn timeout(&self) -> Duration {
        TIMEOUT + self.delay().unwrap_or_default()
    }

    fn forget_late_steps(&mut self, now: Instant) {
        let timeout = self.timeout();
        let is_over = |step: &Step| now.duration_since(step.at) >= if step.text.is_some() { LONGEST_DELAY } else { timeout };
        while self.steps.pop_front_if(|step| is_over(step)).is_some() {}
        if self.shown.is_some() && self.steps.front().is_none_or(|step| now.duration_since(step.at) >= timeout) {
            self.shown = None;
            self.is_doubtful = true;
        }
    }

    fn confirm(&mut self, text: &str, now: Instant) {
        if self.steps.is_empty() || text == self.before {
            return;
        }
        if let Some(index) = self.steps.iter().position(|step| step.text.as_deref() == Some(text)) {
            self.delays.push_back(now.duration_since(self.steps[index].at));
            if self.delays.len() > DELAYS {
                self.delays.pop_front();
            }
            self.steps.drain(..=index);
            self.before = text.to_owned();
            self.is_doubtful = false;
        } else if self.steps.iter().all(|step| step.text.is_some()) {
            self.clear();
            self.is_doubtful = true;
        }
    }
}

impl Shown {
    /// Where the user types a command.
    fn typing_place(&self) -> Option<Place<'_>> {
        if self.state.is_alternate || self.state.hides_typing || !self.blocks.active().is_typing() {
            return None;
        }
        let extent = self.extent();
        let mut row = usize::from(self.cursor.row) + extent.rows_above as usize;
        for number in extent.top..extent.end {
            let line = self.received_line(number)?;
            let rows = line.rows(self.state.size.columns);
            if let Some(start) = rows.get(row) {
                return Some(Place { number, line, row, text: text_to(line, *start, self.cursor.column.into()) });
            }
            row -= rows.len();
        }
        None
    }

    /// The predicted line and cursor after the last step. The rest of the line is empty or a suggestion of the shell, which changes with
    /// each key.
    fn predicted(&self, place: &Place, text: &str) -> Option<Predicted> {
        let same = place.line.text.chars().zip(text.chars()).take_while(|(one, other)| one == other).map(|(one, _)| one.len_utf8());
        let mut line = place.line.part(0..same.sum())?;
        for character in text[line.text.len()..].chars() {
            let style = if character.is_alphanumeric() { style_at_end(&line) } else { CellStyle::default() };
            // As in VS Code, until the shell has answered.
            line.push(character.encode_utf8(&mut [0; 4]), 1, &CellStyle { faint: true, ..style }, None);
        }
        let width = self.state.size.columns;
        let rows = line.rows(width);
        let used: usize =
            line.cells().skip_while(|(range, _)| Some(&range.start) < rows.last()).map(|(_, columns)| usize::from(columns)).sum();
        // The shell moves the cursor to the next row when one is full.
        let is_full = used >= usize::from(width);
        let row = usize::from(self.cursor.row) + rows.len() - 1 + usize::from(is_full);
        let row = u16::try_from(row.checked_sub(place.row)?).ok().filter(|row| *row < self.state.size.rows)?;
        let column = if is_full { 0 } else { used as u16 };
        Some(Predicted { number: place.number, line: Arc::new(line), cursor: Cursor { column, row, ..self.cursor } })
    }

    fn is_blank_after(&self, place: &Place) -> bool {
        let rest = place.line.text.get(place.text.len()..).unwrap_or_default();
        let mut below = (place.number + 1..self.extent().end).filter_map(|number| self.received_line(number));
        rest.trim().is_empty() && below.all(|line| line.text.trim().is_empty())
    }

    /// Before a key is sent to the terminal. Returns the line that has to be painted.
    pub fn press(&mut self, typed: Typed<'_>, now: Instant) -> Option<u64> {
        self.predictions.forget_late_steps(now);
        let Some(place) = self.typing_place() else {
            self.predictions.clear();
            return None;
        };
        let start = match self.blocks.active().command {
            Some(command) if command.line == place.number => text_to(place.line, 0, command.cell as usize).len(),
            _ => 0,
        };
        let last = match self.predictions.steps.back() {
            Some(step) => step.text.clone(),
            None => Some(place.text.clone()),
        };
        let next = |mut text: String, change: Option<char>| {
            match change {
                Some(character) if is_simple(character) => text.push(character),
                None if text.len() > start && text.pop().is_some_and(is_simple) => {}
                _ => return None,
            }
            // A shell writes its command from the last row up.
            self.predicted(&place, &text).is_some().then_some(text)
        };
        let mut texts = Vec::new();
        match typed {
            Typed::Text(typed) => typed.chars().fold(last, |text, character| {
                let text = text.and_then(|text| next(text, Some(character)));
                texts.push(text.clone());
                text
            }),
            Typed::Backspace => {
                texts.push(last.and_then(|text| next(text, None)));
                None
            }
            Typed::Other => {
                texts.push(None);
                None
            }
        };
        let is_quiet = self.predictions.quiet_until.is_some_and(|until| now < until);
        let is_noticeable = self.predictions.delay().is_some_and(|delay| delay > NOTICEABLE_DELAY);
        let can_show = is_noticeable && !is_quiet && !self.predictions.is_doubtful;
        let shows = self.predictions.shown.is_some() || can_show && self.is_blank_after(&place);
        let shown = texts.last().cloned().flatten().filter(|_| shows).and_then(|text| self.predicted(&place, &text));

        let (number, before) = (place.number, place.text);
        let predictions = &mut self.predictions;
        if predictions.steps.is_empty() {
            predictions.before = before;
        }
        predictions.steps.extend(texts.into_iter().map(|text| Step { text, at: now }));
        predictions.shown = shown.or(predictions.shown.take());
        predictions.shown.as_ref().map(|_| number)
    }

    /// After an update, and at the time of `settles_at`. Returns the line that has to be painted.
    pub fn settle(&mut self, now: Instant) -> Option<u64> {
        let before = self.predictions.shown.as_ref().map(|shown| shown.number);
        self.predictions.forget_late_steps(now);
        let place = self.typing_place().map(|place| (place.number, place.text));
        let predictions = &mut self.predictions;
        match place {
            Some((number, text)) if predictions.line == Some(number) => predictions.confirm(&text, now),
            place => {
                predictions.clear();
                predictions.line = place.map(|(number, _)| number);
                predictions.quiet_until = Some(now + predictions.timeout());
            }
        }
        if predictions.shown.is_some() {
            let text = predictions.steps.iter().all(|step| step.text.is_some()).then(|| predictions.steps.back()?.text.clone()).flatten();
            // The received part has its real colors.
            let shown = text.and_then(|text| self.predicted(&self.typing_place()?, &text));
            self.predictions.shown = shown;
        }
        before.or(self.predictions.shown.as_ref().map(|shown| shown.number))
    }

    /// When the shown prediction is given up without an answer.
    pub fn settles_at(&self) -> Option<Instant> {
        let predictions = &self.predictions;
        predictions.shown.as_ref().and(predictions.steps.front()).map(|step| step.at + predictions.timeout())
    }

    /// With a predicted cursor.
    pub fn cursor(&self) -> Cursor {
        self.predictions.shown.as_ref().map_or(self.cursor, |shown| shown.cursor)
    }

    /// With a predicted line.
    pub fn line(&self, number: u64) -> Option<&Arc<Line>> {
        match &self.predictions.shown {
            Some(shown) if shown.number == number && !self.state.is_alternate => Some(&shown.line),
            _ => self.received_line(number),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Block, Blocks, Change, Extent, NewBlocks, Position, Size, State, Update};

    const PROMPT: &str = "$ ";
    const DELAY: Duration = Duration::from_millis(200);

    struct Typing {
        shown: Shown,
        now: Instant,
    }

    impl Typing {
        /// A shell with a prompt, on a connection with this delay.
        fn new(delay: Duration) -> Self {
            let mut this = Self { shown: Shown::default(), now: Instant::now() };
            let blocks = vec![Block { command: Some(Position { line: 0, cell: 2 }), ..Block::default() }];
            this.update(Update {
                state: Some(State { size: Size { columns: 10, rows: 4, ..Size::default() }, ..State::default() }),
                extent: Some(Extent { end: 1, ..Extent::default() }),
                blocks: Some(NewBlocks { from: 0, blocks }),
                ..Update::default()
            });
            this.answer(PROMPT, 2);
            this.wait(Duration::from_secs(2));
            // The first letter measures the delay.
            this.press(Typed::Text("a"));
            this.wait(delay);
            this.answer("$ a", 3);
            this
        }

        fn wait(&mut self, time: Duration) {
            self.now += time;
            if self.shown.settles_at().is_some_and(|at| at <= self.now) {
                self.shown.settle(self.now);
            }
        }

        fn press(&mut self, typed: Typed<'_>) {
            self.shown.press(typed, self.now);
        }

        fn update(&mut self, update: Update) {
            self.shown.apply(update).unwrap();
            self.shown.settle(self.now);
        }

        fn answer(&mut self, text: &str, column: u16) {
            self.answer_line(Line { text: text.into(), ..Line::default() }, column, 0);
        }

        fn answer_line(&mut self, middle: Line, column: u16, row: u16) {
            let cursor = Some(Cursor { column, row, ..Cursor::default() });
            self.update(Update { cursor, changes: vec![Change { number: 0, start: 0, end: 0, middle }], ..Update::default() });
        }

        /// The first line with the cursor as `|`.
        #[track_caller]
        fn shows(&self, expected: &str) {
            let cursor = self.shown.cursor();
            let mut text = self.shown.line(0).unwrap().text.clone();
            text.insert(usize::from(cursor.row) * 10 + usize::from(cursor.column), '|');
            assert_eq!(text, expected);
        }
    }

    #[test]
    fn typed_letters_show_before_the_answer() {
        let mut typing = Typing::new(DELAY);
        typing.press(Typed::Text("b"));
        typing.shows("$ ab|");
        typing.press(Typed::Text("c"));
        typing.press(Typed::Backspace);
        typing.press(Typed::Text("d"));
        typing.shows("$ abd|");
        typing.wait(DELAY);
        typing.answer("$ ab", 4);
        typing.shows("$ abd|");
        // The shell answers several keys at once.
        typing.answer("$ abd", 5);
        typing.shows("$ abd|");
        assert_eq!(typing.shown.settles_at(), None);
    }

    #[test]
    fn nothing_is_predicted_on_fast_connections() {
        let mut typing = Typing::new(Duration::from_millis(5));
        typing.press(Typed::Text("b"));
        typing.shows("$ a|");
    }

    #[test]
    fn a_wrong_prediction_is_dropped() {
        let mut typing = Typing::new(DELAY);
        typing.press(Typed::Text("bc"));
        typing.shows("$ abc|");
        // As in the normal mode of vi.
        typing.answer("$ a", 2);
        typing.shows("$ |a");
        // The next letter only shows after a right prediction.
        typing.answer("$ a", 3);
        typing.press(Typed::Text("b"));
        typing.shows("$ a|");
        typing.answer("$ ab", 4);
        typing.press(Typed::Text("c"));
        typing.shows("$ abc|");
    }

    #[test]
    fn a_prediction_without_an_answer_ends() {
        let mut typing = Typing::new(DELAY);
        typing.press(Typed::Text("b"));
        typing.wait(DELAY + TIMEOUT);
        typing.shows("$ a|");
        // The late answer still tells the delay.
        typing.wait(DELAY);
        typing.answer("$ ab", 4);
        typing.press(Typed::Text("c"));
        typing.shows("$ abc|");
    }

    #[test]
    fn the_prompt_is_not_deleted() {
        let mut typing = Typing::new(DELAY);
        typing.press(Typed::Backspace);
        typing.shows("$ |");
        typing.press(Typed::Backspace);
        typing.shows("$ |");
    }

    #[test]
    fn other_keys_end_the_prediction() {
        let mut typing = Typing::new(DELAY);
        typing.press(Typed::Text("b"));
        typing.press(Typed::Other);
        typing.press(Typed::Text("c"));
        typing.shows("$ ab|");
        typing.answer("$ ab", 4);
        typing.shows("$ ab|");
        typing.answer("$ cab", 3);
        typing.shows("$ c|ab");
        typing.wait(Duration::from_secs(1));
        // There is text after the cursor.
        typing.press(Typed::Text("d"));
        typing.shows("$ c|ab");
    }

    #[test]
    fn suggestions_are_hidden_while_letters_are_unanswered() {
        let mut typing = Typing::new(DELAY);
        typing.press(Typed::Text("bc"));
        typing.answer("$ about", 4);
        typing.shows("$ abc|");
        typing.answer("$ abcd", 5);
        typing.shows("$ abc|d");
    }

    #[test]
    fn a_full_row_continues_in_the_next() {
        let mut typing = Typing::new(DELAY);
        typing.press(Typed::Text("bcdefgh"));
        typing.shows("$ abcdefgh|");
        assert_eq!((typing.shown.cursor().column, typing.shown.cursor().row), (0, 1));
        typing.press(Typed::Text("i"));
        typing.shows("$ abcdefghi|");
        typing.press(Typed::Backspace);
        typing.press(Typed::Backspace);
        typing.shows("$ abcdefg|");
        let line = Line { text: "$ abcdefgh ".into(), ..Line::default() };
        typing.answer_line(line, 0, 1);
        typing.shows("$ abcdefg|");
    }

    #[test]
    fn letters_continue_the_style_of_a_word() {
        let mut typing = Typing::new(DELAY);
        let bold = CellStyle { bold: true, ..CellStyle::default() };
        let line = Line { text: "$ a".into(), styles: vec![(2..3, bold)], ..Line::default() };
        typing.answer_line(line, 3, 0);
        typing.press(Typed::Text("b c"));
        let faint = CellStyle { faint: true, ..CellStyle::default() };
        assert_eq!(typing.shown.line(0).unwrap().styles, [(2..3, bold), (3..4, CellStyle { faint: true, ..bold }), (4..6, faint)]);
        let line = Line { text: "$ ab".into(), styles: vec![(2..4, bold)], ..Line::default() };
        typing.answer_line(line, 4, 0);
        assert_eq!(typing.shown.line(0).unwrap().styles, [(2..4, bold), (4..6, faint)]);
    }

    #[test]
    fn nothing_is_predicted_while_a_program_runs() {
        let mut typing = Typing::new(DELAY);
        let block = Block { command: Some(Position { line: 0, cell: 2 }), is_started: true, ..Block::default() };
        assert!(Blocks::default().all().len() == 1);
        typing.update(Update { blocks: Some(NewBlocks { from: 0, blocks: vec![block] }), ..Update::default() });
        typing.press(Typed::Text("b"));
        typing.shows("$ a|");
    }
}
