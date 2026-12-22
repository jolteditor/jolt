//! The text that a check of the saved files saw, and where its places are by now.
//!
//! Some servers run a tool that reads files from the disk, as rust-analyzer runs `cargo check` after a
//! save. They send that tool's problems and suggestions with their places in the saved text, also
//! after later edits. IntelliJ takes them for places in the current text.

use std::ops::Range;

use ropey::Rope;

/// A part of the text that was replaced: where it was, and where its replacement is.
#[derive(Debug, Clone, PartialEq)]
struct Hunk {
    old: Range<usize>,
    new: Range<usize>,
}

impl Hunk {
    /// Moves an offset after the hunk to the current text, or back.
    fn moved(&self, offset: usize) -> usize {
        offset + self.new.end - self.old.end
    }

    fn moved_back(&self, offset: usize) -> usize {
        offset + self.old.end - self.new.end
    }
}

#[derive(Debug, Clone)]
pub(crate) struct CheckedText {
    text: Rope,
    /// In order, with unchanged text between them.
    hunks: Vec<Hunk>,
}

impl CheckedText {
    pub fn new(text: Rope) -> Self {
        Self { text, hunks: Vec::new() }
    }

    /// A text that has become `current` in an unknown way.
    pub fn replaced(text: Rope, current: &Rope) -> Self {
        let mut hunk = Hunk { old: 0..text.len_chars(), new: 0..current.len_chars() };
        trim(&mut hunk, &text, current);
        let hunks = if hunk.old.is_empty() && hunk.new.is_empty() { Vec::new() } else { vec![hunk] };
        Self { text, hunks }
    }

    pub fn text(&self) -> &Rope {
        &self.text
    }

    #[cfg(test)]
    fn is_current(&self) -> bool {
        self.hunks.is_empty()
    }

    /// The characters `range` of the current text were replaced by `inserted` ones, which made it `current`.
    pub fn change(&mut self, range: &Range<usize>, inserted: usize, current: &Rope) {
        let first = self.hunks.partition_point(|hunk| hunk.new.end < range.start);
        let last = self.hunks.partition_point(|hunk| hunk.new.start <= range.end).max(first);
        let touched = &self.hunks[first..last];
        let start = touched.first().map_or(range.start, |hunk| hunk.new.start.min(range.start));
        let end = touched.last().map_or(range.end, |hunk| hunk.new.end.max(range.end));
        let before = first.checked_sub(1).map(|index| &self.hunks[index]);
        let old_start = before.map_or(start, |hunk| hunk.moved_back(start));
        let old_end = touched.last().or(before).map_or(end, |hunk| hunk.moved_back(end));
        let moved = |offset: usize| offset + inserted - range.len();
        for hunk in &mut self.hunks[last..] {
            hunk.new = moved(hunk.new.start)..moved(hunk.new.end);
        }
        let mut hunk = Hunk { old: old_start..old_end, new: start..moved(end) };
        trim(&mut hunk, &self.text, current);
        // Undoing an edit leaves nothing of it.
        let changed = !hunk.old.is_empty() || !hunk.new.is_empty();
        self.hunks.splice(first..last, changed.then_some(hunk));
    }

    /// Where a part of the checked text is now. Edits inside resize it; none if it was only partly
    /// replaced. The same rules as `apply_edit`.
    pub fn current_range(&self, range: &Range<usize>) -> Option<Range<usize>> {
        let mut found = range.clone();
        for hunk in &self.hunks {
            if hunk.old.start >= range.end {
                break;
            } else if hunk.old.end <= range.start {
                found = hunk.moved(range.start)..hunk.moved(range.end);
            } else if hunk.old.start >= range.start && hunk.old.end <= range.end {
                found.end = hunk.moved(range.end);
            } else {
                return None;
            }
        }
        Some(found)
    }

    /// Where a part of the checked text that is to be replaced is now; none if it is another text by
    /// now, or continues a word that it didn't.
    pub fn range_to_replace(&self, range: &Range<usize>, current: &Rope) -> Option<Range<usize>> {
        let found = self.current_range(range)?;
        let same = found.end <= current.len_chars() && self.text.slice(range.clone()) == current.slice(found.clone());
        let around = |text: &Rope, range: &Range<usize>| {
            (range.start.checked_sub(1).and_then(|offset| text.get_char(offset)), text.get_char(range.end))
        };
        let ((old_before, old_after), (before, after)) = (around(&self.text, range), around(current, &found));
        let unharmed = if range.is_empty() {
            // Nothing but its neighbors tells an insertion's place.
            (old_before, old_after) == (before, after)
        } else {
            let is_word = |char: Option<char>| char.is_some_and(|char| char.is_alphanumeric() || char == '_');
            let (first, last) = (self.text.get_char(range.start), self.text.get_char(range.end - 1));
            !(is_word(first) && is_word(before) && !is_word(old_before)) && !(is_word(last) && is_word(after) && !is_word(old_after))
        };
        (same && unharmed).then_some(found)
    }
}

/// Leaves out what is the same at the hunk's start and end.
fn trim(hunk: &mut Hunk, old: &Rope, new: &Rope) {
    let same = |a: ropey::iter::Chars, b: ropey::iter::Chars| a.zip(b).take_while(|(a, b)| a == b).count();
    let start = same(old.slice(hunk.old.clone()).chars(), new.slice(hunk.new.clone()).chars());
    hunk.old.start += start;
    hunk.new.start += start;
    let end = same(
        old.slice(hunk.old.clone()).chars_at(hunk.old.len()).reversed(),
        new.slice(hunk.new.clone()).chars_at(hunk.new.len()).reversed(),
    );
    hunk.old.end -= end;
    hunk.new.end -= end;
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Text {
        checked: CheckedText,
        now: Rope,
    }

    impl Text {
        fn new(text: &str) -> Self {
            Self { checked: CheckedText::new(Rope::from_str(text)), now: Rope::from_str(text) }
        }

        fn change(&mut self, range: Range<usize>, text: &str) -> &mut Self {
            self.now.remove(range.clone());
            self.now.insert(range.start, text);
            self.checked.change(&range, text.chars().count(), &self.now);
            self
        }

        /// What is now at the place of `part`.
        fn found(&self, part: &str) -> Option<String> {
            let text = self.checked.text().to_string();
            let start = text[..text.find(part).unwrap()].chars().count();
            let range = start..start + part.chars().count();
            self.checked.current_range(&range).map(|range| self.now.slice(range).to_string())
        }

        fn can_replace(&self, part: &str) -> bool {
            let start = self.checked.text().to_string().find(part).unwrap();
            self.checked.range_to_replace(&(start..start + part.len()), &self.now).is_some()
        }
    }

    #[test]
    fn places_follow_edits() {
        let mut text = Text::new("one two three four");
        text.change(0..0, "\n\n").change(6..9, "2").change(14..14, "!!");
        assert_eq!(text.now, "\n\none 2 three !!four");
        assert_eq!(
            (text.found("one"), text.found("three"), text.found("four")),
            (Some("one".into()), Some("three".into()), Some("four".into()))
        );
        assert_eq!((text.found("two"), text.found("wo th"), text.found("one two t")), (Some("2".into()), None, Some("one 2 t".into())));
    }

    #[test]
    fn undone_edits_leave_nothing() {
        let mut text = Text::new("one two three");
        text.change(4..7, "").change(0..0, "x").change(5..5, "two").change(0..1, "");
        assert!(text.checked.is_current());
        // Typed and taken back letter by letter.
        text.change(5..5, "a").change(6..6, "b").change(6..7, "").change(5..6, "");
        assert!(text.checked.is_current());
        // Loaded again as a whole.
        text.change(0..13, "one 2 three");
        assert_eq!(text.found("three"), Some("three".into()));
    }

    #[test]
    fn many_edits_agree_with_the_texts() {
        let source: String = (0..400).map(|index| char::from_u32(0x4e00 + index).unwrap()).collect();
        let mut text = Text::new(&source);
        let mut seed = 7usize;
        let mut random = |below: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) % below
        };
        for round in 0..300 {
            let start = random(text.now.len_chars() + 1);
            let end = (start + random(4)).min(text.now.len_chars());
            let inserted: String = (0..random(5)).map(|_| char::from_u32(0x3041 + random(40) as u32).unwrap()).collect();
            text.change(start..end, &inserted);
            // Every character is its own, so its place can be looked up.
            let now = text.now.to_string();
            for (offset, char) in source.chars().enumerate() {
                let place = now.chars().position(|other| other == char);
                let found = text.checked.range_to_replace(&(offset..offset + 1), &text.now);
                if let Some(found) = &found {
                    assert_eq!(Some(found.start), place, "round {round}");
                }
            }
        }
        let kept = source.chars().filter(|char| text.now.chars().any(|other| other == *char)).count();
        assert!(kept > 20, "{kept}");
    }

    #[test]
    fn only_the_same_text_is_replaced() {
        let mut text = Text::new("let mut a = unused;");
        text.change(0..0, "\n").change(9..10, "b");
        assert!(text.can_replace("mut ") && text.can_replace("unused") && !text.can_replace("a"));
        // Another word: the suggestion's name no longer fits.
        text.change(19..19, "2");
        assert!(!text.can_replace("unused"));
        text.change(19..20, "").change(5..5, "x");
        assert!(text.can_replace("unused") && !text.can_replace("mut "));
        let insertion = |text: &Text, offset: usize| text.checked.range_to_replace(&(offset..offset), &text.now);
        assert_eq!(insertion(&text, 12), Some(14..14));
        text.change(14..14, "&");
        assert_eq!(insertion(&text, 12), None);
    }
}
