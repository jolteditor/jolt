// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/ide/util/gotoByName/ActionAsyncProvider.kt
// - platform/lang-impl/src/com/intellij/ide/util/gotoByName/ActionSearchUtil.kt
// - platform/lang-impl/src/com/intellij/ide/util/gotoByName/GotoActionModel.java
// - platform/lang-impl/src/com/intellij/ide/util/gotoByName/GroupMapping.kt
// - platform/searchEverywhere/frontend/src/providers/actions/SeActionsProvider.kt

//! The actions Search Everywhere finds.

use std::cmp::Ordering;
use std::collections::HashMap;

use gpui::{App, SharedString};
use jolt_ui::name_matcher::{MatcherBuilder, MatchingMode, MinusculeMatcher, build_matcher};
use jolt_ui::popup_menu::{ActionAvailability, ActionCatalog, ActionGroups, MenuEntry};

/// `BONUS_FOR_SPACE_IN_PATTERN`.
const BONUS_FOR_SPACE_IN_PATTERN: i32 = 100;

/// An action that matches the pattern (`GotoActionModel.MatchedValue` with its `ActionWrapper`).
#[derive(Clone)]
pub(super) struct ActionItem {
    pub id: SharedString,
    pub text: String,
    /// The menu path it is under (`GroupMapping.getBestGroupName`).
    pub location: Option<String>,
    pub shortcut: Option<SharedString>,
    pub icon: Option<SharedString>,
    pub description: Option<SharedString>,
    pub enabled: bool,
    pub weight: i32,
    mode: MatchMode,
}

/// `GotoActionModel.MatchMode`, in its order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum MatchMode {
    Name,
    Description,
    Group,
}

/// `buildMatcher`: a pattern with a space matches word by word (`WordPrefixMatcher`).
enum Matcher {
    Words(Vec<String>),
    Name(Box<MinusculeMatcher>),
}

fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).map(str::to_lowercase)
}

/// `WordPrefixMatcher.matches`: each of the pattern's words starts one of the text's.
fn words_match(pattern: &[String], text: &str) -> bool {
    let text: Vec<String> = words(text).collect();
    !pattern.is_empty() && pattern.iter().all(|word| text.iter().any(|candidate| candidate.starts_with(word.as_str())))
}

impl Matcher {
    fn new(pattern: &str) -> Self {
        if pattern.contains(' ') {
            Self::Words(words(pattern).collect())
        } else {
            Self::Name(Box::new(build_matcher(&format!("*{pattern}"), MatchingMode::IgnoreCase)))
        }
    }

    fn matches(&self, text: &str) -> bool {
        match self {
            Self::Words(pattern) => words_match(pattern, text),
            Self::Name(matcher) => matcher.matches(text),
        }
    }
}

/// `GotoActionModel.actionMatches`: what of the action matches.
fn action_matches(matcher: &Matcher, pattern: &[String], text: &str, description: Option<&str>, group: Option<&str>) -> Option<MatchMode> {
    if matcher.matches(text) {
        return Some(MatchMode::Name);
    }
    if description.is_some_and(|description| !description.is_empty() && description != text && words_match(pattern, description)) {
        return Some(MatchMode::Description);
    }
    let group = group?;
    (matcher.matches(&format!("{group} {text}")) || matcher.matches(&format!("{text} {group}"))).then_some(MatchMode::Group)
}

/// `buildWeightMatcher`.
fn weight_matcher(pattern: &str) -> MinusculeMatcher {
    MatcherBuilder::new(&format!("*{pattern}")).preferring_start_matches().build()
}

/// `calcElementWeight`, or without a match of the text itself `MatchedValue.calcMatchingDegree`.
fn weight(matcher: &MinusculeMatcher, pattern: &str, text: &str) -> i32 {
    let trimmed = text.trim_matches(|c: char| !c.is_alphanumeric());
    if matcher.matches(trimmed) {
        let bonus = if pattern.trim().contains(' ') { BONUS_FOR_SPACE_IN_PATTERN } else { 0 };
        return (matcher.matching_degree(trimmed) + bonus).max(0);
    }
    let (text, pattern) = (text.to_lowercase(), pattern.to_lowercase());
    // `getRank`, and one more for an action that isn't a group.
    let rank = if text.strip_suffix("...").unwrap_or(&text) == pattern {
        3
    } else if text.starts_with(&pattern) {
        2
    } else if text.contains(&pattern) {
        1
    } else {
        0
    };
    rank + 1
}

/// `ActionWrapper.compareWeights`, for actions of one weight.
fn compare(a: &ActionItem, b: &ActionItem) -> Ordering {
    fn key(item: &ActionItem) -> String {
        item.text.strip_suffix("...").unwrap_or(&item.text).to_lowercase()
    }
    b.weight
        .cmp(&a.weight)
        .then_with(|| b.enabled.cmp(&a.enabled))
        .then_with(|| a.mode.cmp(&b.mode))
        .then_with(|| key(a).cmp(&key(b)))
        .then_with(|| a.text.len().cmp(&b.text.len()))
        .then_with(|| a.location.cmp(&b.location))
        .then_with(|| a.id.cmp(&b.id))
}

/// `GotoActionModel.buildGroupMappings`: the menu path of each action in the main menu, the first
/// it is under.
fn group_names(cx: &App) -> HashMap<SharedString, String> {
    fn walk(entries: &[MenuEntry], path: &mut Vec<String>, names: &mut HashMap<SharedString, String>) {
        for entry in entries {
            let MenuEntry::Item(item) = entry else { continue };
            match &item.submenu {
                Some(children) => {
                    path.push(item.text.replace('_', "").replace('&', ""));
                    walk(children, path, names);
                    path.pop();
                }
                None => {
                    names.entry(item.id.clone()).or_insert_with(|| path.join(" | "));
                }
            }
        }
    }
    let mut names = HashMap::new();
    walk(&ActionGroups::entries("MainMenu", cx), &mut Vec::new(), &mut names);
    names
}

/// `findItems`: the actions that match `pattern`, those that can't run now only with
/// `include_disabled`, the best first.
pub(super) fn search(pattern: &str, include_disabled: bool, cx: &App) -> Vec<ActionItem> {
    if pattern.trim().is_empty() {
        return Vec::new();
    }
    let matcher = Matcher::new(pattern);
    let weights = weight_matcher(pattern);
    let pattern_words: Vec<String> = words(pattern).collect();
    let mut groups = group_names(cx);
    let mut found: Vec<ActionItem> = ActionCatalog::actions(cx)
        .into_iter()
        .filter_map(|action| {
            let location = groups.remove(&action.id).filter(|name| !name.is_empty());
            let mode = action_matches(&matcher, &pattern_words, &action.text, action.description.as_deref(), location.as_deref())?;
            let enabled = ActionAvailability::enabled(&action.id, &action.text, cx);
            (enabled || include_disabled).then(|| ActionItem {
                weight: weight(&weights, pattern, &action.text),
                id: action.id,
                text: action.text.to_string(),
                location,
                shortcut: action.shortcut,
                icon: action.icon,
                description: action.description,
                enabled,
                mode,
            })
        })
        .collect();
    found.sort_by(compare);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_names_descriptions_and_groups() {
        let mode = |pattern: &str, text, description, group| {
            action_matches(&Matcher::new(pattern), &words(pattern).collect::<Vec<_>>(), text, description, group)
        };
        assert_eq!(mode("split", "Split Right", None, None), Some(MatchMode::Name));
        assert_eq!(mode("spl ri", "Split Right", None, None), Some(MatchMode::Name));
        assert_eq!(mode("two", "Split Right", Some("Split the editor into two"), None), Some(MatchMode::Description));
        assert_eq!(mode("windowsplit", "Split Right", None, Some("Window")), Some(MatchMode::Group));
        assert_eq!(mode("zzz", "Split Right", Some("Split"), Some("Window")), None);
    }

    #[test]
    fn weighs_a_match_at_the_start_most() {
        let of = |text| weight(&weight_matcher("log"), "log", text);
        assert!(of("Log Settings") > of("Show Git Log"));
        // No match in the text: only its rank.
        assert_eq!(of("Commit"), 1);
    }
}
