//! Searching the lines of a terminal. The worker finds the matches, `Matches` has them on the client.

use std::ops::Range;

use crate::Extent;

/// The most matches that are looked for, the newest first (`LivePreviewController.MATCHES_LIMIT`).
pub const MATCHES_LIMIT: usize = 10_000;

/// What to look for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    /// Returned in `Found`, to recognize results of an earlier query.
    pub number: u32,
    pub text: String,
    pub is_case_sensitive: bool,
    pub is_regex: bool,
}

/// Matches found since the previous update.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// `Query::number`.
    pub query: u32,
    /// The text isn't a valid regular expression.
    pub is_invalid: bool,
    /// Applied in order.
    pub parts: Vec<FoundPart>,
    /// All lines have been searched, or as many as needed for `MATCHES_LIMIT`.
    pub is_complete: bool,
}

/// All matches in a range of lines. They replace earlier ones in it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FoundPart {
    pub lines: Range<u64>,
    /// In order.
    pub matches: Vec<Match>,
}

/// A match within a line, in bytes of its text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Match {
    pub line: u64,
    pub start: usize,
    pub end: usize,
}

/// The matches known to the client.
#[derive(Clone, Debug, Default)]
pub struct Matches {
    all: Vec<Match>,
    /// The first line that has been searched. The ones after it have been too.
    from: Option<u64>,
    is_complete: bool,
}

impl Matches {
    /// Adds what was found, and removes matches in lines that no longer exist.
    pub fn apply(&mut self, found: Found, extent: Extent) {
        for FoundPart { lines, matches } in found.parts {
            let at = |line: u64| self.all.partition_point(|known| known.line < line);
            let replaced = at(lines.start)..at(lines.end);
            self.all.splice(replaced, matches);
            self.from = Some(self.from.map_or(lines.start, |from| from.min(lines.start)));
        }
        self.is_complete = found.is_complete;
        let gone = self.all.partition_point(|known| known.line < extent.first);
        self.all.drain(..gone.max(self.all.len().saturating_sub(MATCHES_LIMIT + 1)));
    }

    /// Whether the lines from this one on have been searched.
    pub fn have_searched(&self, line: u64) -> bool {
        self.is_complete || self.from.is_some_and(|from| from <= line)
    }

    pub fn len(&self) -> usize {
        self.all.len()
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    /// The position of a match, from 0.
    pub fn position(&self, wanted: Match) -> Option<usize> {
        self.all.binary_search(&wanted).ok()
    }

    /// The first match from a line on, otherwise the last one.
    pub fn first_from(&self, line: u64) -> Option<Match> {
        self.all.get(self.all.partition_point(|known| known.line < line)).or(self.all.last()).copied()
    }

    /// The next match, or the previous one. After the last one comes the first.
    pub fn step(&self, from: Match, forward: bool) -> Option<Match> {
        let after = self.all.partition_point(|known| *known <= from);
        let before = self.all.partition_point(|known| *known < from);
        if forward { self.all.get(after).or(self.all.first()).copied() } else { self.all[..before].last().or(self.all.last()).copied() }
    }

    pub fn in_line(&self, line: u64) -> &[Match] {
        let start = self.all.partition_point(|known| known.line < line);
        let count = self.all[start..].partition_point(|known| known.line == line);
        &self.all[start..start + count]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(lines: Range<u64>, matches: &[u64]) -> FoundPart {
        FoundPart { lines, matches: matches.iter().map(|line| Match { line: *line, start: 0, end: 1 }).collect() }
    }

    fn lines(matches: &Matches) -> Vec<u64> {
        matches.all.iter().map(|known| known.line).collect()
    }

    #[test]
    fn parts_replace_each_other() {
        let mut matches = Matches::default();
        let extent = Extent { first: 2, top: 10, ..Extent::default() };
        let parts = vec![part(10..u64::MAX, &[10, 12]), part(6..10, &[6, 6, 8])];
        matches.apply(Found { parts, ..Found::default() }, extent);
        assert_eq!(lines(&matches), [6, 6, 8, 10, 12]);
        assert!(matches.have_searched(6) && !matches.have_searched(5));

        let parts = vec![part(12..u64::MAX, &[13]), part(0..6, &[1, 3])];
        matches.apply(Found { parts, is_complete: true, ..Found::default() }, extent);
        assert_eq!(lines(&matches), [3, 6, 6, 8, 10, 13]);
        assert_eq!(matches.in_line(6).len(), 2);
        assert!(matches.in_line(7).is_empty());
    }

    #[test]
    fn stepping_goes_around() {
        let mut matches = Matches::default();
        assert_eq!(matches.first_from(0), None);
        matches.apply(Found { parts: vec![part(0..9, &[1, 4, 7])], ..Found::default() }, Extent::default());
        let at = |line| Match { line, start: 0, end: 1 };
        assert_eq!(matches.first_from(2), Some(at(4)));
        assert_eq!(matches.first_from(8), Some(at(7)));
        assert_eq!(matches.step(at(4), true), Some(at(7)));
        assert_eq!(matches.step(at(7), true), Some(at(1)));
        assert_eq!(matches.step(at(1), false), Some(at(7)));
        // One that is gone.
        assert_eq!(matches.step(at(5), true), Some(at(7)));
        assert_eq!(matches.step(at(5), false), Some(at(4)));
        assert_eq!(matches.position(at(4)), Some(1));
    }
}
