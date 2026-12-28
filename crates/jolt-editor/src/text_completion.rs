// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ui/TextFieldWithAutoCompletionListProvider.java
// - platform/analysis-api/src/com/intellij/codeInsight/completion/PlainPrefixMatcher.java
// - platform/analysis-impl/src/com/intellij/codeInsight/completion/BaseCompletionLookupArranger.java

//! The order of the values suggested in a text field.

use std::cmp::Ordering;

use gpui::SharedString;

use crate::completion_statistics::Choices;

/// `PlainPrefixMatcher.prefixMatches`.
pub(crate) fn has(text: &str, prefix: &str) -> bool {
    text.to_lowercase().contains(&prefix.to_lowercase())
}

/// What decides between items that match.
#[derive(Clone, Copy)]
pub(crate) enum Order<'a> {
    /// How they match, then how lately they were chosen, then a comparison (the default `CompletionSorter`).
    Weighed(&'a Choices, &'a dyn Fn(&str, &str) -> Ordering),
    /// They stay as they are (`CompletionSorter.emptySorter`).
    Given,
}

/// The items with `prefix` in them, those that start with it first, then those chosen before, else by name. What is typed
/// whole comes first of all (`CompletionLookupArrangerImpl.isPrefixItem`).
pub(crate) fn arrange(items: &[SharedString], prefix: &str, by_name: bool, order: Order) -> Vec<usize> {
    let lower = prefix.to_lowercase();
    let key = |index: usize| {
        let item = items[index].to_lowercase();
        let starts = item.starts_with(&lower) || matches!(order, Order::Given);
        if by_name { (false, false, !starts) } else { (items[index].as_ref() != prefix, item != lower, !starts) }
    };
    let mut found: Vec<usize> = (0..items.len()).filter(|index| has(&items[*index], prefix)).collect();
    found.sort_by(|a, b| {
        key(*a).cmp(&key(*b)).then_with(|| match order {
            _ if by_name => jolt_ui::strings::natural_compare(&items[*a], &items[*b]),
            Order::Weighed(choices, compare) => {
                let recent = choices.weight(&items[*b]).cmp(&choices.weight(&items[*a]));
                recent.then_with(|| compare(&items[*a], &items[*b]))
            }
            Order::Given => Ordering::Equal,
        })
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `String.compareTo`.
    fn by_text(a: &str, b: &str) -> Ordering {
        a.encode_utf16().cmp(b.encode_utf16())
    }

    fn texts(items: &[&'static str], prefix: &str, by_name: bool) -> Vec<String> {
        let items: Vec<SharedString> = items.iter().map(|item| SharedString::from(*item)).collect();
        arrange(&items, prefix, by_name, Order::Weighed(&Choices::default(), &by_text))
            .into_iter()
            .map(|index| items[index].to_string())
            .collect()
    }

    #[test]
    fn what_was_chosen_comes_before_the_others_of_its_kind() {
        let items = ["Feature-x", "mirror/release-1.0", "release-1.0", "release-1.1"].map(SharedString::from);
        let choices = Choices { last: 2, stamps: [("mirror/release-1.0".to_owned(), 1), ("release-1.1".to_owned(), 2)].into() };
        assert_eq!(arrange(&items, "re", false, Order::Weighed(&choices, &by_text)), [3, 2, 1, 0]);
        assert_eq!(arrange(&items, "re", true, Order::Weighed(&choices, &by_text)), [2, 3, 0, 1]);
    }

    #[test]
    fn what_has_an_order_keeps_it() {
        let items = ["topic/main", "main", "Feature-x", "maintenance", "main"].map(SharedString::from);
        assert_eq!(arrange(&items, "ma", false, Order::Given), [0, 1, 3, 4]);
        // But for what is typed whole.
        assert_eq!(arrange(&items, "main", false, Order::Given), [1, 4, 0, 3]);
        assert_eq!(arrange(&items, "", false, Order::Given), [0, 1, 2, 3, 4]);
    }

    #[test]
    fn what_starts_as_typed_is_first() {
        let items = ["bugfix/main-menu", "main", "mirror/feature/one", "mirror/main", "mirror/release-1.0", "release-1.1", "release-1.0"];
        assert_eq!(texts(&items, "mai", false), ["main", "bugfix/main-menu", "mirror/main"]);
        assert_eq!(texts(&items, "re", false), ["release-1.0", "release-1.1", "mirror/feature/one", "mirror/release-1.0"]);
        assert!(texts(&items, "zz", false).is_empty());
    }

    #[test]
    fn capitals_come_first_unless_by_name() {
        assert_eq!(texts(&["b-re", "Z-re", "a-re"], "re", false), ["Z-re", "a-re", "b-re"]);
        assert_eq!(texts(&["b-re", "Z-re", "a-re"], "re", true), ["a-re", "b-re", "Z-re"]);
    }
}
