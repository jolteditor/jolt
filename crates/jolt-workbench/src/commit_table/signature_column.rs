// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/table/column/util/VcsLogExternalStatusColumnService.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/table/column/util/WindowedVcsCommitsDataModel.kt

//! The column that tells whether a commit's signature is good: loaded for the rows in view and some beyond them.

use std::collections::HashSet;
use std::ops::Range;
use std::time::Duration;

use gpui::{Context, Task};
use jolt_settings::LogColumn;

use super::CommitTable;
use crate::commit_signatures::{SignatureLoader, Signatures};

/// How many rows it loads before and after those in view.
const ROWS_BEYOND: usize = 15;
/// How long the view and the rows have to rest before.
const WAIT: Duration = Duration::from_millis(300);

/// What the column's cells depend on.
#[derive(Clone, Default, PartialEq)]
struct Seen {
    is_shown: bool,
    /// The rows it loads.
    rows: Range<usize>,
    /// How often the table's rows have changed.
    changes: usize,
}

#[derive(Default)]
pub(super) struct SignatureColumn {
    loader: SignatureLoader,
    known: Signatures,
    seen: Seen,
    /// How often the table's rows have changed.
    pub(super) changes: usize,
    waiting: Option<Task<()>>,
}

impl SignatureColumn {
    pub(super) fn known(&self) -> &Signatures {
        &self.known
    }
}

/// The rows to load with `visible` in view (`expandedVisibleRowsFlow`): those loaded as long as they hold all of them.
fn rows_to_load(loaded: &Range<usize>, visible: Range<usize>, count: usize) -> Range<usize> {
    if visible.is_empty() || (loaded.contains(&visible.start) && visible.end <= loaded.end) {
        return loaded.clone();
    }
    visible.start.saturating_sub(ROWS_BEYOND)..(visible.end + ROWS_BEYOND).min(count)
}

impl CommitTable {
    /// The table was laid out, maybe with other rows in view (`loadDataForVisibleRows`).
    pub(super) fn signatures_in_view(&mut self, cx: &mut Context<Self>) {
        let rows = rows_to_load(&self.signatures.seen.rows, self.visible_rows(cx), self.rows.len());
        let is_shown = self.columns.contains(&LogColumn::Signature);
        let seen = Seen { is_shown, rows, changes: self.signatures.changes };
        if seen == self.signatures.seen {
            return;
        }
        let before = std::mem::replace(&mut self.signatures.seen, seen);
        if !is_shown {
            self.signatures.waiting = None;
            self.signatures.known.clear();
        } else {
            // It doesn't wait where only the column is new, not what it is for.
            let wait = if before == (Seen { is_shown: false, ..self.signatures.seen.clone() }) { Duration::ZERO } else { WAIT };
            self.signatures.waiting = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |this, cx| this.load_signatures(cx)).ok();
            }));
        }
    }

    /// `WindowedVcsCommitsDataModel.requestData`.
    fn load_signatures(&mut self, cx: &mut Context<Self>) {
        let Some(repository) = self.rows.repository.clone() else { return };
        let rows = self.signatures.seen.rows.clone();
        let rows = rows.start..rows.end.min(self.rows.len());
        let hashes: HashSet<String> = rows.filter_map(|row| Some(self.rows.hash(row)?.to_string())).collect();
        self.signatures.known.retain(|hash, _| hashes.contains(hash));
        let missing: Vec<String> = hashes.into_iter().filter(|hash| !self.signatures.known.contains_key(hash)).collect();
        if missing.is_empty() {
            return;
        }
        let loaded = |this: &mut Self, signatures, cx: &mut Context<Self>| {
            this.signatures.known.extend::<Signatures>(signatures);
            cx.notify();
        };
        let known = self.signatures.loader.load(&repository, missing, loaded, cx);
        if !known.is_empty() {
            loaded(self, known, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_more_rows_than_are_in_view() {
        assert_eq!(rows_to_load(&(0..0), 0..10, 100), 0..25);
        assert_eq!(rows_to_load(&(0..25), 12..22, 100), 0..25, "all of them loaded");
        assert_eq!(rows_to_load(&(0..25), 16..26, 100), 1..41);
        assert_eq!(rows_to_load(&(1..41), 85..95, 100), 70..100);
        assert_eq!(rows_to_load(&(1..41), 0..0, 100), 1..41, "nothing in view");
    }
}
