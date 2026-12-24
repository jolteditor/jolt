// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/analysis-impl/src/com/intellij/codeInsight/completion/StatisticsWeigher.java
// - platform/platform-impl/src/com/intellij/psi/statistics/impl/StatisticsUnit.java
// - platform/lang-impl/src/com/intellij/codeInsight/completion/DefaultCompletionStatistician.java
// - platform/lang-impl/src/com/intellij/codeInsight/completion/StatisticsUpdate.kt

//! Which suggestions were chosen last, in each language: of those that match alike they come first.

use std::collections::BTreeMap;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use gpui::{App, Global, Task};

/// `StatisticsManager.RECENCY_OBLIVION_THRESHOLD`: a choice is forgotten once this many others were made since.
const OBLIVION: u32 = 10_000;
/// When a choice counts whose text is still there (`StatisticsUpdate.trackStatistics`).
const SETTLING: Duration = Duration::from_secs(20);

/// The choices of a language, each with its number.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Choices {
    pub last: u32,
    pub stamps: BTreeMap<String, u32>,
}

impl Choices {
    /// `getRecency`, turned around as `LookupStatisticsWeigher.weigh` does: 0 for what was never chosen.
    pub fn weight(&self, text: &str) -> u32 {
        self.stamps.get(text).map_or(0, |stamp| OBLIVION.saturating_sub(self.last - stamp))
    }

    /// `advanceRecencyStamps`.
    fn count(&mut self, text: &str) {
        self.last += 1;
        self.stamps.insert(text.to_owned(), self.last);
        if self.last > OBLIVION * 2 {
            // `trimAncientRecencyEntries`.
            let gone = self.last - OBLIVION;
            self.stamps.retain(|_, stamp| *stamp > gone);
            self.stamps.values_mut().for_each(|stamp| *stamp -= gone);
            self.last = OBLIVION;
        }
    }
}

/// `StatisticsManager`'s state for completion, by language.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompletionStatistics {
    pub languages: BTreeMap<String, Rc<Choices>>,
}

impl Global for CompletionStatistics {}

/// The last choice while it may still be taken back (`ourPendingUpdate`).
#[derive(Default)]
struct Pending {
    last_id: usize,
    choice: Option<(String, String, Task<()>)>,
}

impl Global for Pending {}

/// A choice, and where its text is while changing it takes it back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Choice {
    id: usize,
    pub range: Range<usize>,
}

impl CompletionStatistics {
    /// What was chosen of a language's suggestions.
    pub fn of(language: &str, cx: &App) -> Rc<Choices> {
        cx.try_global::<Self>().and_then(|statistics| statistics.languages.get(language)).cloned().unwrap_or_default()
    }

    /// `collectStatisticChanges` and `trackStatistics`: a suggestion was put at a range of a text.
    pub(crate) fn chosen(language: &str, text: &str, range: Range<usize>, cx: &mut App) -> Choice {
        Self::settle(cx);
        let id = cx.try_global::<Pending>().map_or(0, |pending| pending.last_id) + 1;
        let timer = cx.spawn(async move |cx| {
            cx.background_executor().timer(SETTLING).await;
            cx.update(|cx| {
                // The task is a part of what is settled, so that goes once this one is done.
                cx.defer(move |cx| {
                    if cx.global::<Pending>().last_id == id {
                        Self::settle(cx);
                    }
                });
            });
        });
        cx.set_global(Pending { last_id: id, choice: Some((language.to_owned(), text.to_owned(), timer)) });
        Choice { id, range }
    }

    /// `applyLastCompletionStatisticsUpdate`: counts the last choice.
    pub(crate) fn settle(cx: &mut App) {
        if !cx.has_global::<Pending>() {
            return;
        }
        if let Some((language, text, _)) = cx.global_mut::<Pending>().choice.take() {
            let mut statistics = cx.try_global::<Self>().cloned().unwrap_or_default();
            Rc::make_mut(statistics.languages.entry(language).or_default()).count(&text);
            cx.set_global(statistics);
        }
    }

    /// `cancelLastCompletionStatisticsUpdate`: the text of a choice was changed.
    pub(crate) fn taken_back(choice: &Choice, cx: &mut App) {
        if cx.try_global::<Pending>().is_some_and(|pending| pending.last_id == choice.id) {
            cx.global_mut::<Pending>().choice = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_choice_weighs_most() {
        let mut choices = Choices::default();
        ["one", "two", "three", "one"].iter().for_each(|text| choices.count(text));
        assert!(choices.weight("one") > choices.weight("three") && choices.weight("three") > choices.weight("two"));
        assert_eq!((choices.weight("one"), choices.weight("two"), choices.weight("none")), (OBLIVION, OBLIVION - 2, 0));
    }

    #[test]
    fn old_choices_are_forgotten() {
        let mut choices = Choices::default();
        choices.count("old");
        (0..OBLIVION * 2).for_each(|_| choices.count("new"));
        assert_eq!((choices.weight("old"), choices.weight("new"), choices.stamps.len(), choices.last), (0, OBLIVION, 1, OBLIVION));
    }
}
