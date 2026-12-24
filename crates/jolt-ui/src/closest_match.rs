// Copyright 2000-2023 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/speedSearch/NameFilteringListModel.java
// - platform/platform-api/src/com/intellij/ui/speedSearch/FilteringListModel.java (commit, replace)

//! `NameFilteringListModel`: which row a list selects as its filter changes.
//!
//! The rows are compared with the pattern only as they come back into the list, so narrowing it finds no closest match
//! (docs/fork-candidates.md).

/// The first rows that are the pattern and that start with it, as far as they were noticed.
#[derive(Clone, Debug, Default)]
pub struct ClosestMatch {
    full: Option<usize>,
    starts: Option<usize>,
}

impl ClosestMatch {
    /// `getClosestMatchIndex`.
    pub fn index(&self) -> Option<usize> {
        self.full.or(self.starts)
    }

    /// The list goes from the rows `before` to the rows `after`, each a row's place among all of them; `name` is its text.
    /// Each run of rows that go and come at one place is replaced at once, the last one first.
    pub fn refiltered<'a>(&mut self, before: &[usize], after: &[usize], pattern: &str, name: impl Fn(usize) -> &'a str) {
        let pattern = pattern.to_uppercase();
        let mut changes = Vec::new();
        let (mut from, mut added) = (0, 0);
        loop {
            let (mut to, mut until) = (from, added);
            while before.get(to) != after.get(until) {
                match (before.get(to), after.get(until)) {
                    (Some(gone), Some(come)) if gone > come => until += 1,
                    (None, Some(_)) => until += 1,
                    _ => to += 1,
                }
            }
            if to > from || until > added {
                changes.push((from..to, added..until));
            }
            if to >= before.len() {
                break;
            }
            (from, added) = (to + 1, until + 1);
        }
        for (gone, come) in changes.into_iter().rev() {
            let names: Vec<String> = after[come].iter().map(|row| name(*row).to_uppercase()).collect();
            replace(&mut self.full, gone.clone(), &names, |name| *name == pattern);
            replace(&mut self.starts, gone, &names, |name| name.starts_with(&pattern));
        }
    }
}

/// `NameFilteringListModel.replace`, for one of its two rows.
fn replace(found: &mut Option<usize>, gone: std::ops::Range<usize>, come: &[String], matches: impl Fn(&String) -> bool) {
    if found.is_some_and(|found| found < gone.start) {
        return;
    }
    *found = match come.iter().position(matches) {
        Some(at) => Some(gone.start + at),
        None => found.filter(|found| *found >= gone.end).map(|found| found - gone.end + come.len()),
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: [&str; 5] = ["folds", "src", "fill", "long", "l"];

    fn filter(closest: &mut ClosestMatch, shown: &mut Vec<usize>, pattern: &str) -> Option<usize> {
        let after: Vec<usize> = (0..NAMES.len()).filter(|row| NAMES[*row].contains(pattern)).collect();
        closest.refiltered(shown, &after, pattern, |row| NAMES[row]);
        *shown = after;
        closest.index()
    }

    #[test]
    fn narrowing_notices_no_match() {
        let (mut closest, mut shown) = (ClosestMatch::default(), Vec::new());
        // Every row starts with nothing.
        assert_eq!(filter(&mut closest, &mut shown, ""), Some(0));
        // "folds", the first row, stays: "long" and "l" aren't noticed.
        assert_eq!(filter(&mut closest, &mut shown, "l"), Some(0));
        assert_eq!(shown, [0, 2, 3, 4]);
        // Without the first row there is none.
        assert_eq!(filter(&mut closest, &mut shown, "lo"), None);
        assert_eq!(shown, [3]);
    }

    #[test]
    fn rows_that_come_back_are_noticed() {
        let (mut closest, mut shown) = (ClosestMatch::default(), Vec::new());
        filter(&mut closest, &mut shown, "");
        assert_eq!(filter(&mut closest, &mut shown, "sr"), None);
        // "folds", "fill", "long" and "l" come for "src".
        assert_eq!(filter(&mut closest, &mut shown, "l"), Some(3));
        assert_eq!(shown[3], 4);
        assert_eq!(filter(&mut closest, &mut shown, "x"), None);
        assert_eq!(filter(&mut closest, &mut shown, "f"), Some(0));
    }
}
