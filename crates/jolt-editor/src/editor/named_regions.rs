// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/lang/customFolding/GotoCustomRegionAction.java
// - platform/lang-impl/src/com/intellij/lang/customFolding/CustomFoldingRegionsPopup.java

//! The regions that comments name (`//region Name`, `<editor-fold desc="Name">`), to go to one of them.

use std::ops::Range;

use gpui::Task;

use super::folding::{FoldingKind, found_in_tree};
use super::*;

/// A region between two comments.
pub struct NamedRegion {
    /// Its name, further in for each region around it (`MyFoldingDescriptorWrapper.toString`).
    pub text: SharedString,
    offset: usize,
}

/// `orderByPosition`.
fn listed(mut found: Vec<(Range<usize>, SharedString)>) -> Vec<NamedRegion> {
    found.sort_by_key(|(range, _)| range.start);
    let mut around: Vec<usize> = Vec::new();
    let mut regions = Vec::with_capacity(found.len());
    for (range, name) in found {
        while around.last().is_some_and(|end| range.start >= *end) {
            around.pop();
        }
        regions.push(NamedRegion { text: format!("{}{name}", "   ".repeat(around.len())).into(), offset: range.start });
        around.push(range.end);
    }
    regions
}

impl Editor {
    /// `getCustomFoldingDescriptors`: the file's regions, in their order.
    pub fn named_regions(&self, cx: &App) -> Task<Vec<NamedRegion>> {
        let Some(syntax) = self.document.syntax().cloned() else { return Task::ready(Vec::new()) };
        let text = self.document.rope().clone();
        cx.background_spawn(async move {
            let regions = found_in_tree(&syntax, &text).into_iter().filter(|fold| matches!(fold.kind, Some(FoldingKind::Region { .. })));
            listed(regions.map(|fold| (fold.range, fold.placeholder.unwrap_or_default())).collect())
        })
    }

    /// `CustomFoldingRegionsPopup.navigateTo`.
    pub fn go_to_region(&mut self, region: &NamedRegion, cx: &mut Context<Self>) {
        if region.offset >= self.document.len_chars() {
            return;
        }
        let from = self.saved_place(cx);
        self.start_command();
        self.secondary.clear();
        self.anchor = None;
        self.desired_x = None;
        self.move_caret(self.position_of(region.offset), cx);
        self.scroll_to_center(self.caret, cx);
        self.navigated(from, cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::listed;

    #[test]
    fn regions_in_others_are_further_in() {
        let found = [(20..30, "C"), (0..50, "A"), (5..15, "B"), (22..25, "D"), (50..60, "E")];
        let regions = listed(found.map(|(range, name)| (range, name.into())).into());
        let shown: Vec<_> = regions.iter().map(|region| format!("{}{}", region.offset, region.text)).collect();
        assert_eq!(shown, ["0A", "5   B", "20   C", "22      D", "50E"]);
    }
}
