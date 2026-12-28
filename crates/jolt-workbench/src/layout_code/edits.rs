//! What of a reformatted text to take, where only some of its lines are wanted.

use std::ops::Range;

use jolt_editor::line_status::{LineStatusRange, compute};

/// Replacements of parts of a text, by characters, in order.
pub(crate) type Edits = Vec<(Range<usize>, String)>;

/// What makes `text` like `new` in the lines `wanted`, and where lines are added beside them.
pub(super) fn edits_of(text: &str, new: &str, wanted: &[Range<usize>]) -> Edits {
    let (old_lines, new_lines) = (Lines::of(text), Lines::of(new));
    let mut edits = Edits::new();
    for range in compute(text, new).into_iter().flat_map(by_line) {
        let (from, to) = (range.vcs_line1, range.vcs_line2);
        let is_wanted = wanted
            .iter()
            .any(|lines| if from == to { lines.start <= from && from <= lines.end } else { from < lines.end && lines.start < to });
        if !is_wanted {
            continue;
        }
        // The last line has no line break to go with it, so the one before it does.
        let at_end = to == old_lines.count() || range.line2 == new_lines.count();
        let lines = at_end && from > 0 && range.line1 > 0;
        let old = old_lines.range(from..to, lines);
        let start = text[..old.start].chars().count();
        edits.push((start..start + text[old].chars().count(), new[new_lines.range(range.line1..range.line2, lines)].to_owned()));
    }
    edits
}

/// How many lines differ between two texts (`VcsFacadeImpl.calculateChangedLinesNumber`).
pub(super) fn changed_lines_between(old: &str, new: &str) -> usize {
    compute(old, new).into_iter().map(|range| (range.line2 - range.line1).max(range.vcs_line2 - range.vcs_line1)).sum()
}

/// A change of lines one for one, a line at a time.
fn by_line(range: LineStatusRange) -> Vec<LineStatusRange> {
    let count = range.line2 - range.line1;
    if count == 0 || count != range.vcs_line2 - range.vcs_line1 {
        return vec![range];
    }
    let line = |at: usize| {
        let (line1, vcs_line1) = (range.line1 + at, range.vcs_line1 + at);
        LineStatusRange { line1, line2: line1 + 1, vcs_line1, vcs_line2: vcs_line1 + 1 }
    };
    (0..count).map(line).collect()
}

/// Where a text's lines start, and its length.
struct Lines(Vec<usize>);

impl Lines {
    fn of(text: &str) -> Self {
        let after = text.bytes().enumerate().filter(|(_, byte)| *byte == b'\n').map(|(at, _)| at + 1);
        Self(std::iter::once(0).chain(after).chain([text.len()]).collect())
    }

    fn count(&self) -> usize {
        self.0.len() - 1
    }

    /// The bytes of some lines with the breaks after them, or with those before them.
    fn range(&self, lines: Range<usize>, with_breaks_before: bool) -> Range<usize> {
        let at = |line: usize| if with_breaks_before && line < self.count() { self.0[line] - 1 } else { self.0[line] };
        at(lines.start)..at(lines.end)
    }
}

#[cfg(test)]
mod tests {
    use rand::prelude::*;

    use super::*;

    fn after(text: &str, new: &str, wanted: &[Range<usize>]) -> String {
        let mut chars: Vec<char> = text.chars().collect();
        for (range, with) in edits_of(text, new, wanted).into_iter().rev() {
            chars.splice(range, with.chars());
        }
        chars.into_iter().collect()
    }

    #[test]
    fn only_wanted_lines_become_new() {
        let (text, new) = ("a \nb \nc \n", "a\nb\nc\n");
        assert_eq!(after(text, new, &[1..2]), "a \nb\nc \n");
        assert_eq!(after(text, new, &[0..1, 2..3]), "a\nb \nc\n");
        assert_eq!(after(text, new, &[]), text);
        assert_eq!(after(text, new, &[0..4]), new);
    }

    #[test]
    fn lines_are_added_and_removed_beside_wanted_ones() {
        assert_eq!(after("a\nb\nc\n", "a\n\nb\nc\n", &[1..2]), "a\n\nb\nc\n");
        assert_eq!(after("a\nb\nc\n", "a\n\nb\nc\n", &[2..3]), "a\nb\nc\n");
        assert_eq!(after("a\n\n\nb\n", "a\n\nb\n", &[0..4]), "a\n\nb\n");
        assert_eq!(after("é { x }\nz", "é {\n    x\n}\nz", &[0..1]), "é {\n    x\n}\nz");
    }

    #[test]
    fn the_end_of_a_text_follows_too() {
        assert_eq!(after("a\nb", "a\nb\n", &[1..2]), "a\nb\n");
        assert_eq!(after("a\nb\n\n", "a\nb\n", &[1..4]), "a\nb\n");
        assert_eq!(after("a", "b\n", &[0..1]), "b\n");
        assert_eq!(after("a\nb", "a\nc", &[1..2]), "a\nc");
        assert_eq!(after("", "a\n", &[0..1]), "a\n");
    }

    #[test]
    fn counts_the_longer_side_of_each_change() {
        assert_eq!(changed_lines_between("a\nb\nc\n", "a\nx\ny\nc\n"), 2);
        assert_eq!(changed_lines_between("a\nb\nc\nd\n", "x\nd\n"), 3);
        assert_eq!(changed_lines_between("a\n", "a\n"), 0);
    }

    /// All edits make the new text.
    #[gpui::test(iterations = 300)]
    fn any_texts(mut random: StdRng) {
        let mut line = |_| *["", "", "a", "b", " b", "é", "{", "}"].choose(&mut random).expect("a line");
        let mut old: Vec<&str> = (0..8).map(&mut line).collect();
        let mut new: Vec<&str> = (0..8).map(&mut line).collect();
        old.truncate(random.random_range(1..=8));
        if random.random() {
            // Most of it stays.
            new = old.clone();
            let start = random.random_range(0..=new.len());
            let end = (start + random.random_range(0..3)).min(new.len());
            new.splice(start..end, ["c", ""].into_iter().take(random.random_range(0..3)));
        }
        let (old, new) = (old.join("\n"), new.join("\n"));
        let count = old.split('\n').count();
        assert_eq!(after(&old, &new, std::slice::from_ref(&(0..count))), new, "{old:?}");
    }
}
