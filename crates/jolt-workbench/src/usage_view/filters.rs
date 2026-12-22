// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/usageView-impl/src/com/intellij/usages/impl/UsageFilteringRuleStateImpl.kt
// - platform/usageView-impl/src/com/intellij/usages/impl/UsageFilteringRuleStateRWAware.kt
// - platform/usageView-impl/src/com/intellij/usages/impl/UsageFilteringRuleStateService.java
// - platform/usageView-impl/src/com/intellij/usages/impl/rules/usageFilteringRules.kt

//! The toolbar's filters of a view of code usages: each on shows its kind of usage.
//!
//! No usage Jolt finds is of these kinds yet: text results count as none of them in IntelliJ either
//! (`ReadWriteAccessUsage` and `PsiComment` ask the language), and there are no generated sources.

use std::collections::BTreeSet;

use jolt_settings::AppProperties;

/// `UsageFilteringRuleStateService`'s name.
const KEY: &str = "UsageFilteringRuleState";
const READ_ACCESS: &str = "UsageFiltering.ReadAccess";
const WRITE_ACCESS: &str = "UsageFiltering.WriteAccess";
/// The rules' actions (`platformUsageFilteringRules`). Imports have one only with a language that
/// tells them (`ImportFilteringRule`).
pub(super) const FILTERS: [&str; 4] = [READ_ACCESS, WRITE_ACCESS, "UsageFiltering.GeneratedCode", "UsageFiltering.Comments"];

/// The actions' icons and their sizes: that of comments is made for the editor's inlays.
pub(super) const ICONS: [(&str, f32); 4] = [
    ("AllIcons.Actions.ShowReadAccess", 16.),
    ("AllIcons.Actions.ShowWriteAccess", 16.),
    ("AllIcons.Actions.GeneratedFolder", 16.),
    ("AllIcons.Actions.InlayRenameInComments", 12.),
];

/// The rules that leave usages out in a view, which starts with those last chosen in any.
pub(super) struct Filters(BTreeSet<String>);

fn shared() -> BTreeSet<String> {
    AppProperties::get(KEY).and_then(|value| serde_json::from_value(value).ok()).unwrap_or_default()
}

impl Filters {
    pub fn load() -> Self {
        Self(shared())
    }

    /// Whether the usages of the filter's kind show (`UsageFilteringRuleAction.isSelected`).
    pub fn shows(&self, id: &str) -> bool {
        !self.0.contains(id)
    }

    pub fn toggle(&mut self, id: &str) {
        let hide = self.shows(id);
        let mut shared = shared();
        let mut set = |id: &str, hide: bool| {
            for rules in [&mut self.0, &mut shared] {
                if hide {
                    rules.insert(id.to_owned());
                } else {
                    rules.remove(id);
                }
            }
        };
        set(id, hide);
        // Both kinds of access can't be left out at once.
        let other = match id {
            READ_ACCESS => Some(WRITE_ACCESS),
            WRITE_ACCESS => Some(READ_ACCESS),
            _ => None,
        };
        if let Some(other) = other.filter(|_| hide) {
            set(other, false);
        }
        AppProperties::set(KEY, serde_json::json!(shared));
    }
}
