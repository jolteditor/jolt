//! Where keys and presses take the caret of a text: what fields have in common with texts that can only be selected.

use crate::words::{
    CaretStop, CharClass, Tokens, WordMoves, WordSettings, char_class, hump_at, java_next_word, java_previous_word, java_word_at,
};

/// `CharArrayUtil.isEmptyOrSpaces`, within a line.
fn is_blank(ch: char) -> bool {
    ch == ' ' || ch == '\t'
}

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
    /// Whether it is a field or an area rather than an HTML pane, which can only be selected in. Left and Right go
    /// from one end of what is selected in them to the other (`DarculaUIUtil.getPatchedNextVisualPositionFrom`).
    pub in_field: bool,
}

impl Moves<'_> {
    /// Where an action of `DefaultEditorKit` or Aqua's moves the caret, and whether it selects on the way.
    pub fn by_key(&self, action: &str) -> Option<(usize, bool)> {
        let (caret, len) = (self.caret, self.chars.len());
        let (start, end) = self.selection;
        let crosses = self.in_field && start != end;
        let (row_start, row_end) = (self.row_at)(caret);
        Some(match action {
            // `NextVisualPositionAction`: from the end of a selection that they go toward, they go on past it.
            "caret-backward" if crosses && caret == end => (start, false),
            "caret-forward" if crosses && caret == start => (end, false),
            "caret-backward" => (caret.saturating_sub(1), false),
            "caret-forward" => (caret + 1, false),
            "selection-backward" => (caret.saturating_sub(1), true),
            "selection-forward" => (caret + 1, true),
            // At the text's end they do nothing, so what is selected stays. An HTML pane's text has one more place before it.
            "caret-previous-word" => (self.previous_java_word(), caret == 0 && self.in_field),
            "caret-next-word" => (self.next_java_word(), caret == len),
            "selection-previous-word" => (self.previous_java_word(), true),
            "selection-next-word" => (self.next_java_word(), true),
            "selection-begin-paragraph" => (self.paragraph_at(caret).0, true),
            "selection-end-paragraph" => ((self.paragraph_at(caret).1 + 1).min(len), true),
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
        let (_, line_end) = self.line_at(self.caret);
        let target = match name {
            "EditorNextWord" => self.next_word(other_humps),
            "EditorPreviousWord" => self.previous_word(other_humps),
            "EditorLineStart" => self.line_start(),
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

    /// `DefaultEditorKit.NextWordAction`: the next word, but to the end of the paragraph first.
    fn next_java_word(&self) -> usize {
        let (_, end) = self.paragraph_at(self.caret);
        let next = java_next_word(self.chars, self.caret);
        if self.caret == end { next } else { next.min(end) }
    }

    /// `PreviousWordAction`: the one before, but first to the end of the paragraph that it is in.
    fn previous_java_word(&self) -> usize {
        let (start, _) = self.paragraph_at(self.caret);
        let previous = java_previous_word(self.chars, self.caret);
        let is_word = self.chars.get(previous).is_some_and(|ch| !ch.is_whitespace());
        if previous < start && is_word { self.paragraph_at(previous).1 } else { previous }
    }

    /// `DefaultEditorKit.DeleteWordAction`: what the deletion of the next or the previous word takes, seen from
    /// `from`. It stays in the paragraph, and at the paragraph's edge takes the line break alone.
    pub fn word_to_delete(&self, from: usize, forward: bool) -> (usize, usize) {
        let (start, end) = self.paragraph_at(from);
        let paragraph = &self.chars[start..end];
        match forward {
            true if from == end => (from, (end + 1).min(self.chars.len())),
            true => (from, start + java_next_word(paragraph, from - start)),
            false if from == start => (start.saturating_sub(1), from),
            false => (start + java_previous_word(paragraph, from - start), from),
        }
    }

    /// The line around a character, without its line break.
    pub fn line_at(&self, index: usize) -> (usize, usize) {
        if self.one_line { (0, self.chars.len()) } else { self.paragraph_at(index) }
    }

    /// `Utilities.getParagraphElement`, without its line break.
    fn paragraph_at(&self, index: usize) -> (usize, usize) {
        let start = self.chars[..index].iter().rposition(|ch| *ch == '\n').map_or(0, |at| at + 1);
        (start, self.chars[index..].iter().position(|ch| *ch == '\n').map_or(self.chars.len(), |at| index + at))
    }

    /// `EditorActionUtil.moveCaretToLineStart`.
    fn line_start(&self) -> usize {
        let line = self.line_at(self.caret);
        let text_column = |(from, to): (usize, usize)| self.chars[from..to].iter().position(|ch| !is_blank(*ch));
        if !self.words.smart_home {
            return line.0;
        }
        if self.caret > line.0 {
            return text_column(line).map(|column| line.0 + column).filter(|text| *text < self.caret).unwrap_or(line.0);
        }
        // `findSmartIndentColumn`: the indentation of the last line with a text. The caret goes that far even in a line that is
        // shorter, and so into the next one (`TextComponentEditorImpl.logicalPositionToOffset`).
        let above = std::iter::successors(Some(line), |(start, _)| start.checked_sub(1).map(|end| self.line_at(end)));
        above.map(text_column).find_map(|column| column).map_or(line.0, |column| (line.0 + column).min(self.chars.len()))
    }

    /// The lines of what is selected with a line break: the one after them, or else the one before; the caret's line without a
    /// selection (`DeleteLineAction.getRangeToDelete`).
    pub fn lines_to_delete(&self) -> (usize, usize) {
        let (start, end) = self.selection;
        // A selection that ends at the start of a line has nothing of that one.
        let last = if end > start { end - 1 } else { end };
        let (from, to) = (self.line_at(start).0, self.line_at(last).1);
        if to < self.chars.len() { (from, to + 1) } else { (from.saturating_sub(1), to) }
    }

    /// What is selected, or from the caret to the line's start or end, and there the line break (`CutLineActionHandler`).
    pub fn to_line_edge(&self, to_start: bool) -> (usize, usize) {
        let (caret, (start, end)) = (self.caret, self.line_at(self.caret));
        match self.selection {
            (from, to) if from < to => (from, to),
            _ if to_start => (if caret == start { start.saturating_sub(1) } else { start }, caret),
            _ => (caret, self.with_blank_rest(caret, end)),
        }
    }

    /// What Cut up to Line End takes, whatever is selected (`CutLineEndAction.getEndOffset`).
    pub fn to_cut_forward(&self) -> (usize, usize) {
        (self.caret, self.with_blank_rest(self.caret, self.line_at(self.caret).1))
    }

    /// The end of a line, after its line break if nothing but blanks is left of it.
    fn with_blank_rest(&self, from: usize, end: usize) -> usize {
        if end < self.chars.len() && self.chars[from..end].iter().all(|ch| is_blank(*ch)) { end + 1 } else { end }
    }

    /// What Cut Line Backward takes: up to the caret from the start of the line before (`CutLineBackwardAction`).
    pub fn to_cut_backward(&self) -> (usize, usize) {
        let (start, _) = self.line_at(self.caret);
        (self.line_at(start.saturating_sub(1)).0, self.caret)
    }

    /// The blanks and line breaks before the caret, where nothing is selected (`HungryBackspaceAction`).
    pub fn blanks_before(&self) -> Option<(usize, usize)> {
        let is_blank = |at: &usize| is_blank(self.chars[*at]) || self.chars[*at] == '\n';
        let count = (0..self.caret).rev().take_while(is_blank).count();
        (count > 0 && self.selection.0 == self.selection.1).then_some((self.caret - count, self.caret))
    }

    /// How many line breaks Join Lines makes blanks, and where the first line ends (`JoinLinesAction`).
    pub fn to_join(&self) -> (usize, usize) {
        let (start, end) = self.selection;
        let first = self.line_at(start).1;
        if start == end {
            return (1, first);
        }
        let breaks = self.chars[first.min(end)..end].iter().filter(|ch| **ch == '\n').count();
        (breaks - usize::from(breaks > 0 && self.chars[end - 1] == '\n'), first)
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
