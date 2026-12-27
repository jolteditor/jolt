//! Where keys and presses take the caret of a text: what fields have in common with texts that can only be selected.

use crate::words::{
    CaretStop, CharClass, Tokens, WordMoves, WordSettings, char_class, hump_at, java_next_word, java_previous_word, java_word_at,
};

/// A text with a caret in it. All places are characters.
pub(crate) struct Moves<'a> {
    pub chars: &'a [char],
    pub caret: usize,
    /// Where what is selected starts and ends, both the caret's place if nothing is.
    pub selection: (usize, usize),
    /// The row around a character: its first one, and the last place for a caret in it.
    pub row_at: &'a dyn Fn(usize) -> (usize, usize),
    pub words: WordSettings,
    /// Whether the whole text is a line to the editor's actions, as HTML is: its root element has the head and the body
    /// (`TextComponentDocument.getLineEndOffset`).
    pub one_line: bool,
}

impl Moves<'_> {
    /// Where an action of `DefaultEditorKit` or Aqua's moves the caret, and whether it selects on the way.
    pub fn by_key(&self, action: &str) -> Option<(usize, bool)> {
        let (chars, caret, len) = (self.chars, self.caret, self.chars.len());
        let (start, end) = self.selection;
        let has_selection = start != end;
        let (row_start, row_end) = (self.row_at)(caret);
        Some(match action {
            // `NextVisualPositionAction`: a selection collapses to the side moved toward.
            "caret-backward" if has_selection => (start, false),
            "caret-forward" if has_selection => (end, false),
            "caret-backward" => (caret.saturating_sub(1), false),
            "caret-forward" => (caret + 1, false),
            "selection-backward" => (caret.saturating_sub(1), true),
            "selection-forward" => (caret + 1, true),
            "caret-previous-word" => (java_previous_word(chars, caret), false),
            "caret-next-word" => (java_next_word(chars, caret), false),
            "selection-previous-word" => (java_previous_word(chars, caret), true),
            "selection-next-word" => (java_next_word(chars, caret), true),
            "caret-begin-line" => (row_start, false),
            "caret-end-line" => (row_end, false),
            // Aqua's: to the end of the line, and from there on to the next one's.
            "caret-begin-line-and-up" if caret > row_start => (row_start, false),
            "caret-begin-line-and-up" => ((self.row_at)(caret.saturating_sub(1)).0, false),
            "caret-end-line-and-down" if caret < row_end => (row_end, false),
            "caret-end-line-and-down" => ((self.row_at)((caret + 1).min(len)).1, false),
            "selection-begin-line" => (row_start, true),
            "selection-end-line" => (row_end, true),
            "caret-begin" => (0, false),
            "caret-end" => (len, false),
            // Aqua's page moves with Shift select to the start in one line, either way (`VerticalPageAction` finds the start for a
            // point a page off the line).
            "selection-begin" | "selection-page-up" | "selection-page-down" | "selection-page-left" => (0, true),
            "selection-end" | "selection-page-right" => (len, true),
            "unselect" => (caret, false),
            _ => return None,
        })
    }

    /// Where an editor action of the keymap does (`TextComponentEditorAction`), by the editor's rules for words.
    pub fn by_action(&self, id: &str) -> Option<(usize, bool)> {
        let (name, extend) = id.strip_suffix("WithSelection").map_or((id, false), |name| (name, true));
        let (name, other_humps) = name.strip_suffix("InDifferentHumpsMode").map_or((name, false), |name| (name, true));
        let (line_start, line_end) = self.line_at(self.caret);
        let target = match name {
            "EditorNextWord" => self.next_word(other_humps),
            "EditorPreviousWord" => self.previous_word(other_humps),
            "EditorLineStart" => line_start,
            "EditorLineEnd" => line_end,
            "EditorTextStart" => 0,
            "EditorTextEnd" => self.chars.len(),
            _ => return None,
        };
        // `moveCaretToNextWord` does nothing at the text's end, so what is selected stays.
        Some((target, extend || name.ends_with("Word") && target == self.caret))
    }

    fn word_moves(&self, other_humps: bool) -> WordMoves<impl Fn(usize) -> Option<char>> {
        let camel = self.words.camel != other_humps;
        WordMoves { at: |i: usize| self.chars.get(i).copied(), camel, tokens: Tokens::None, literals: Vec::new() }
    }

    /// The line around a character, without its line break.
    fn line_at(&self, index: usize) -> (usize, usize) {
        if self.one_line {
            return (0, self.chars.len());
        }
        let start = self.chars[..index].iter().rposition(|ch| *ch == '\n').map_or(0, |at| at + 1);
        (start, self.chars[index..].iter().position(|ch| *ch == '\n').map_or(self.chars.len(), |at| index + at))
    }

    /// `EditorActionUtil.moveCaretToNextWord`, to where the settings have it stop.
    fn next_word(&self, other_humps: bool) -> usize {
        let (len, (_, end)) = (self.chars.len(), self.line_at(self.caret));
        // `getNextLineStopOffset`.
        let max = match self.words.line_stops.forward() {
            CaretStop::None => len,
            _ if end == len => len,
            CaretStop::End | CaretStop::Both if self.caret < end => end,
            CaretStop::Start | CaretStop::Both => end + 1,
            CaretStop::End => self.line_at(end + 1).1,
        };
        self.word_moves(other_humps).next(self.caret, max, self.words.word_stops.forward())
    }

    /// `EditorActionUtil.moveCaretToPreviousWord`.
    fn previous_word(&self, other_humps: bool) -> usize {
        let (start, _) = self.line_at(self.caret);
        // `getPreviousLineStopOffset`.
        let min = match self.words.line_stops.backward() {
            CaretStop::None => 0,
            _ if start == 0 => 0,
            CaretStop::Start | CaretStop::Both if self.caret > start => start,
            CaretStop::End | CaretStop::Both => start - 1,
            CaretStop::Start => self.line_at(start - 1).0,
        };
        self.word_moves(other_humps).previous(self.caret, min, self.words.word_stops.backward())
    }

    /// What a deletion to the end of the word takes (`getRangeToWordEnd`).
    pub fn to_word_end(&self, other_humps: bool) -> (usize, usize) {
        let (_, end) = self.line_at(self.caret);
        let max = if self.caret < end { end } else { (end + 1).min(self.chars.len()) };
        (self.caret, self.word_moves(other_humps).next(self.caret, max, CaretStop::Both))
    }

    /// What a deletion to its start takes (`getRangeToWordStart`).
    pub fn to_word_start(&self, other_humps: bool) -> (usize, usize) {
        let (start, _) = self.line_at(self.caret);
        let min = if self.caret > start { start } else { start.saturating_sub(1) };
        (self.word_moves(other_humps).previous(self.caret, min, CaretStop::Start), self.caret)
    }

    /// What `KillToWordEndAction` cuts, or `KillToWordStartAction`: line breaks don't stop them.
    pub fn to_kill(&self, to_end: bool) -> (usize, usize) {
        let words = self.word_moves(false);
        if to_end {
            (self.caret, words.next(self.caret, self.chars.len(), CaretStop::End))
        } else {
            (words.previous(self.caret, 0, CaretStop::Start), self.caret)
        }
    }

    /// Extend Selection (`SelectWordAtCaretAction.DefaultHandler`): the hump, the word, the line or the text, whichever is the
    /// smallest around the selection. Gives where that starts, and where the caret goes.
    pub fn extended_selection(&self) -> Option<(usize, usize)> {
        let is_word = |at: usize| self.chars.get(at).is_some_and(|ch| char_class(*ch) == CharClass::Identifier);
        let line = self.line_at(self.caret.min(self.chars.len().checked_sub(1)?));
        let mut at = self.caret.min(self.chars.len() - 1);
        if at > 0 && !is_word(at) && is_word(at - 1) {
            at -= 1;
        }
        let mut ranges = vec![line, (0, self.chars.len())];
        if is_word(at) {
            let start = (0..at).rev().take_while(|at| is_word(*at)).last().unwrap_or(at);
            let end = (at..self.chars.len()).find(|at| !is_word(*at)).unwrap_or(self.chars.len());
            ranges.push((start, end));
            let hump = hump_at(|at| self.chars.get(at).copied(), start, end, at);
            ranges.extend((self.words.camel && hump.0 + 1 < hump.1).then_some(hump));
        }
        let around = |range: &(usize, usize)| range.0 <= self.selection.0 && self.selection.1 <= range.1 && *range != self.selection;
        let (start, end) = ranges.into_iter().filter(around).min_by_key(|range| range.1 - range.0).unwrap_or((0, self.chars.len()));
        // `TextComponentSelectionModel.setSelection`: the caret stays where it is if that is the start.
        Some(if self.caret == start { (end, start) } else { (start, end) })
    }
}

/// What a second or third press at the character `index` selects, the caret at its end, and where a drag from there goes on selecting
/// from (`DefaultCaret.selectWord`, `selectLine`).
pub(crate) fn selected_by_presses(chars: &[char], index: usize, presses: usize, row: (usize, usize)) -> Option<((usize, usize), usize)> {
    match presses {
        0 | 1 => None,
        2 => {
            let word = java_word_at(chars, index);
            Some((word, word.0))
        }
        _ => Some((row, index)),
    }
}
