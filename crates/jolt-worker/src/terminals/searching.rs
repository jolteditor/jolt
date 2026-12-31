//! The search of one client in its terminal: first the screen, then the scrollback from the newest line to the oldest, a part at a time.

use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use jolt_terminal::{Found, FoundPart, Line, MATCHES_LIMIT, Match, Query, Screen};
use jolt_text::search::{Search, SearchOptions};

/// How long to search at once. Keys wait for that long.
const SEARCHES_FOR: Duration = Duration::from_millis(5);

/// The number of lines read at once. After more new lines than this, the search starts again at the newest.
const LINES_AT_ONCE: u64 = 200;

pub struct Searching {
    query: u32,
    /// `None` if it isn't valid.
    pattern: Option<Search>,
    is_alternate: bool,
    /// The lines of the scrollback that have been searched.
    searched: Range<u64>,
    /// The number of matches in them.
    count: usize,
    /// The lowest `Screen::changed_from` since `follow` was called.
    changed_from: u64,
    is_complete: bool,
    screen: Option<FoundPart>,
    /// Not sent.
    found: Option<Found>,
}

impl Searching {
    /// `None` if there is nothing to look for.
    pub fn new(query: &Query) -> Option<Self> {
        let options = SearchOptions { case_sensitive: query.is_case_sensitive, regex: query.is_regex, ..SearchOptions::default() };
        let pattern = Search::new(&query.text, options)?.ok();
        let is_invalid = pattern.is_none();
        Some(Self {
            query: query.number,
            pattern,
            is_alternate: false,
            searched: u64::MAX..u64::MAX,
            count: 0,
            changed_from: u64::MAX,
            is_complete: is_invalid,
            screen: None,
            found: is_invalid.then(|| Found { query: query.number, is_invalid, is_complete: true, ..Found::default() }),
        })
    }

    pub fn is_complete(&self) -> bool {
        self.is_complete
    }

    pub fn has_found(&self) -> bool {
        self.found.is_some()
    }

    pub fn take_found(&mut self) -> Option<Found> {
        self.found.take()
    }

    /// Has to be called for each snapshot that isn't passed to `follow`.
    pub fn skip(&mut self, now: &Screen) {
        self.changed_from = self.changed_from.min(now.changed_from);
    }

    /// Searches the screen and the new lines above it. `read` returns lines of the scrollback.
    pub fn follow(&mut self, now: &Screen, read: impl Fn(Range<u64>) -> Vec<Arc<Line>>) {
        self.skip(now);
        let Some(pattern) = &self.pattern else { return };
        let changed_from = std::mem::replace(&mut self.changed_from, u64::MAX);
        let top = now.extent.top;
        let mut parts = Vec::new();
        if self.is_alternate != now.state.is_alternate {
            self.is_alternate = now.state.is_alternate;
            self.searched = u64::MAX..u64::MAX;
            self.screen = None;
            parts.push(FoundPart { lines: 0..u64::MAX, matches: Vec::new() });
        }
        self.searched.end = self.searched.end.min(changed_from).min(top);
        if self.searched.start > self.searched.end || top - self.searched.end > LINES_AT_ONCE {
            self.searched = top..top;
            self.count = 0;
            self.is_complete = false;
        } else if self.searched.end < top {
            let part = search(pattern, self.searched.end..top, &read(self.searched.end..top));
            self.count += part.matches.len();
            self.searched.end = top;
            parts.push(part);
        }
        let screen = FoundPart { lines: top..u64::MAX, ..search(pattern, top..now.extent.end, &now.lines) };
        if self.screen.as_ref() != Some(&screen) {
            self.screen = Some(screen.clone());
            parts.push(screen);
        }
        if !parts.is_empty() {
            self.add(parts);
        }
    }

    /// Searches older lines, for a limited time. Called after `follow` or `skip`.
    pub fn search_older(&mut self, now: &Screen, read: impl Fn(Range<u64>) -> Vec<Arc<Line>>) {
        let Some(pattern) = &self.pattern else { return };
        if self.is_complete || self.is_alternate != now.state.is_alternate {
            return;
        }
        let (first, end, until) = (now.extent.first, self.searched.start, Instant::now() + SEARCHES_FOR);
        let mut found = Vec::new();
        while self.searched.start > first && self.count <= MATCHES_LIMIT && Instant::now() < until {
            let lines = self.searched.start.saturating_sub(LINES_AT_ONCE).max(first)..self.searched.start;
            let matches = search(pattern, lines.clone(), &read(lines.clone())).matches;
            self.count += matches.len();
            self.searched.start = lines.start;
            found.push(matches);
        }
        self.is_complete = self.searched.start <= first || self.count > MATCHES_LIMIT;
        let matches = found.into_iter().rev().flatten().collect();
        self.add(vec![FoundPart { lines: self.searched.start..end, matches }]);
    }

    fn add(&mut self, parts: Vec<FoundPart>) {
        let found = self.found.get_or_insert_with(|| Found { query: self.query, ..Found::default() });
        found.parts.extend(parts);
        found.is_complete = self.is_complete;
    }
}

fn search(pattern: &Search, lines: Range<u64>, texts: &[Arc<Line>]) -> FoundPart {
    let in_line = |(line, text): (u64, &Arc<Line>)| {
        let matches = pattern.find_in_line(&text.text);
        matches.map(move |(start, end)| Match { line, start, end }).collect::<Vec<_>>()
    };
    FoundPart { matches: (lines.start..).zip(texts).flat_map(in_line).collect(), lines }
}

#[cfg(test)]
mod tests {
    use jolt_terminal::{Extent, Matches, State};

    use super::*;

    /// A terminal with 5 lines on the screen, where every tenth line has the text.
    fn screen(lines: u64) -> Screen {
        let extent = Extent { first: 3, top: lines - 5, rows_above: 0, end: lines };
        Screen { extent, changed_from: extent.top, lines: read(extent.top..lines), ..Screen::default() }
    }

    fn read(lines: Range<u64>) -> Vec<Arc<Line>> {
        let text = |line: u64| if line.is_multiple_of(10) { format!("a Match {line}") } else { "a line".into() };
        lines.map(|line| Arc::new(Line { text: text(line), ..Line::default() })).collect()
    }

    fn query(text: &str) -> Query {
        Query { number: 7, text: text.into(), is_regex: true, ..Query::default() }
    }

    #[test]
    fn it_searches_everything_and_follows() {
        let mut searching = Searching::new(&query("match")).unwrap();
        let mut matches = Matches::default();
        let mut update = |searching: &mut Searching, now: &Screen| {
            searching.follow(now, read);
            while !searching.is_complete() {
                searching.search_older(now, read);
            }
            let found = searching.take_found()?;
            assert_eq!(found.query, 7);
            matches.apply(found, now.extent);
            Some(matches.len())
        };
        let count = |lines: u64| Some(((lines - 1) / 10) as usize);
        for lines in [2000, 2001, 2100, 9000] {
            assert_eq!(update(&mut searching, &screen(lines)), count(lines), "{lines}");
        }
        assert_eq!(update(&mut searching, &screen(9000)), None);
        assert_eq!(matches.first_from(0), Some(Match { line: 10, start: 2, end: 7 }));

        // The alternate screen has other lines.
        let state = State { is_alternate: true, ..State::default() };
        let alternate = Screen { state, lines: read(10..12), extent: Extent { end: 2, ..Extent::default() }, ..Screen::default() };
        searching.follow(&alternate, read);
        searching.search_older(&alternate, |_| unreachable!());
        matches.apply(searching.take_found().unwrap(), alternate.extent);
        assert_eq!(matches.first_from(0), Some(Match { line: 0, start: 2, end: 7 }));
        assert_eq!(matches.len(), 1);
    }

    #[test]
    fn it_stops_at_the_limit() {
        let mut searching = Searching::new(&query("line")).unwrap();
        let now = screen(50_000);
        searching.follow(&now, read);
        while !searching.is_complete() {
            searching.search_older(&now, read);
        }
        let mut matches = Matches::default();
        matches.apply(searching.take_found().unwrap(), now.extent);
        assert_eq!(matches.len(), MATCHES_LIMIT + 1);
        assert!(searching.searched.start > 30_000);
    }

    #[test]
    fn a_wrong_expression_is_told() {
        assert!(Searching::new(&query("")).is_none());
        let mut searching = Searching::new(&query("(")).unwrap();
        searching.follow(&screen(10), read);
        assert!(searching.is_complete() && searching.take_found().unwrap().is_invalid);
    }
}
