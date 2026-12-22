// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/find/impl/FindPopupSearchState.kt
// - platform/lang-impl/src/com/intellij/find/impl/FindPopupResultsAutoloadHandler.kt

//! How far a search in Find in Files has got: its results load a page at a time, the next one as
//! the list is scrolled near its end or while the rows don't fill it.
//!
//! IntelliJ searches again from the start for each page, with a higher cap. Jolt goes on from
//! where the last page ended, so a page's limit here is what the cap grows by.

use std::{collections::HashSet, path::PathBuf, sync::Arc};

/// The advanced setting `ide.usages.page.size`, at its default (`ShowUsagesAction.getUsagesPageSize`).
const USAGES_PAGE_SIZE: usize = 100;

#[derive(Default)]
pub(super) struct SearchState {
    /// The last page ended short of its limit: there are no more matches.
    pub exhausted: bool,
    /// The last further page added no row, so loading more by itself can't fill the list either
    /// (every match of a file on one line). Scrolling still asks for more.
    pub autoload_stalled: bool,
    /// The file of the first result, which stays at the top.
    pub first_result: Option<Arc<PathBuf>>,
    /// The matches and the files found so far, for the info label.
    pub occurrences: usize,
    files: HashSet<Arc<PathBuf>>,
}

impl SearchState {
    /// The matches a page looks for: a page at first, then half of one (`beginLoadMorePass`).
    pub fn page_limit(load_more: bool) -> usize {
        if load_more { USAGES_PAGE_SIZE / 2 } else { USAGES_PAGE_SIZE }
    }

    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    pub fn record_file(&mut self, path: &Arc<PathBuf>) {
        if !self.files.contains(path) {
            self.files.insert(path.clone());
        }
    }

    /// `recordPassFinished`, with the matches the page found and the rows it added.
    pub fn record_page(&mut self, load_more: bool, occurrences: usize, rows_added: usize) {
        self.occurrences += occurrences;
        self.exhausted = occurrences < Self::page_limit(load_more);
        if load_more && rows_added == 0 {
            self.autoload_stalled = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_short_of_its_limit_is_the_last() {
        let mut state = SearchState::default();
        state.record_page(false, 100, 100);
        assert!(!state.exhausted);
        state.record_page(true, 50, 50);
        assert!(!state.exhausted);
        state.record_page(true, 49, 49);
        assert!(state.exhausted && !state.autoload_stalled);
        assert_eq!(state.occurrences, 199);
    }

    #[test]
    fn a_page_without_new_rows_stops_loading_by_itself() {
        let mut state = SearchState::default();
        state.record_page(false, 100, 1);
        assert!(!state.autoload_stalled);
        state.record_page(true, 50, 0);
        assert!(state.autoload_stalled && !state.exhausted);
    }
}
