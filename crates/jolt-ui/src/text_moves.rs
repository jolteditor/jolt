//! Where keys and presses take the caret of a text: what fields have in common with texts that can only be selected.

use crate::words::{CaretStop, Tokens, WordMoves, java_next_word, java_previous_word, java_word_at};

/// A text with a caret in it. All places are characters.
pub(crate) struct Moves<'a> {
    pub chars: &'a [char],
    pub caret: usize,
    /// Where what is selected starts and ends, both the caret's place if nothing is.
    pub selection: (usize, usize),
    /// The row around a character: its first one, and the last place for a caret in it.
    pub row_at: &'a dyn Fn(usize) -> (usize, usize),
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
        let (row_start, row_end) = (self.row_at)(self.caret);
        let words = WordMoves { at: |i: usize| self.chars.get(i).copied(), camel: false, tokens: Tokens::None, literals: Vec::new() };
        let target = match name {
            "EditorNextWord" => words.next(self.caret, self.chars.len(), CaretStop::End),
            "EditorPreviousWord" => words.previous(self.caret, 0, CaretStop::Start),
            "EditorLineStart" => row_start,
            "EditorLineEnd" => row_end,
            "EditorTextStart" => 0,
            "EditorTextEnd" => self.chars.len(),
            _ => return None,
        };
        Some((target, extend))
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
