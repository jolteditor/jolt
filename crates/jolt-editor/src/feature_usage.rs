// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/featureStatistics/FeatureUsageTrackerImpl.java
// - platform/platform-impl/src/com/intellij/featureStatistics/FeatureDescriptor.java
// - platform/platform-api/resources/PlatformProductivityFeatures.xml

//! How often the user uses what tips tell about, to stop telling about what they know.

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{App, Global};

/// Choosing a suggestion with Tab.
pub const COMPLETION_REPLACE: &str = "editing.completion.replace";
/// Choosing one with Control and a dot.
pub const COMPLETION_CONTROL_DOT: &str = "editing.completion.finishByCtrlDot";
/// Moving the caret while the list shows.
pub const COMPLETION_CONTROL_ARROWS: &str = "editing.completion.cancelByControlArrows";

/// Another dot after one leaves only commands (`AppCommandCompletionSettings.showCounts`).
pub const FILTER_COMMANDS: &str = "completion.command.filter";

const HOUR: u64 = 1000 * 60 * 60;
const DAY: u64 = HOUR * 24;

/// `FeatureDescriptor`, from `PlatformProductivityFeatures.xml`.
struct Feature {
    id: &'static str,
    min_usage_count: u32,
    first_show: u64,
    successive_show: u64,
}

/// The features that Jolt has tips for.
const FEATURES: [Feature; 3] = [
    Feature { id: COMPLETION_REPLACE, min_usage_count: 5, first_show: 6, successive_show: 8 },
    Feature { id: COMPLETION_CONTROL_DOT, min_usage_count: 5, first_show: 4, successive_show: 8 },
    Feature { id: COMPLETION_CONTROL_ARROWS, min_usage_count: 3, first_show: 2, successive_show: 3 },
];

/// What is kept of a feature. Times are in milliseconds since 1970, 0 for never.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Statistics {
    pub count: u32,
    pub shown_count: u32,
    pub last_shown: u64,
    pub last_used: u64,
}

/// `FeatureUsageTracker`'s state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FeatureUsage {
    pub first_run: u64,
    pub features: BTreeMap<String, Statistics>,
}

impl Global for FeatureUsage {}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_millis() as u64)
}

impl FeatureUsage {
    fn change(cx: &mut App, change: impl FnOnce(&mut Self)) {
        let mut usage = cx.try_global::<Self>().cloned().unwrap_or_default();
        if usage.first_run == 0 {
            usage.first_run = now();
        }
        change(&mut usage);
        cx.set_global(usage);
    }

    /// `triggerFeatureUsed`.
    pub fn used(id: &str, cx: &mut App) {
        Self::change(cx, |usage| {
            let feature = usage.features.entry(id.to_owned()).or_default();
            (feature.count, feature.last_used) = (feature.count.saturating_add(1), now());
        });
    }

    /// Whether to tell about it once more, which counts as told, after fewer than `most` times.
    pub fn is_shown_again(id: &str, most: u32, cx: &mut App) -> bool {
        let shown = cx.try_global::<Self>().and_then(|usage| usage.features.get(id)).map_or(0, |feature| feature.shown_count);
        if shown < most {
            Self::change(cx, |usage| usage.features.entry(id.to_owned()).or_default().shown_count += 1);
        }
        shown < most
    }

    /// `CompletionUtil.shouldShowFeature`: whether to tell about it, which counts as told.
    pub fn should_show(id: &str, cx: &mut App) -> bool {
        let shows = Self::is_advertised(id, cx);
        if shows {
            Self::change(cx, |usage| {
                let feature = usage.features.entry(id.to_owned()).or_default();
                (feature.shown_count, feature.last_shown) = (feature.shown_count.saturating_add(1), now());
            });
        }
        shows
    }

    /// `isToBeAdvertisedInLookup`.
    pub fn is_advertised(id: &str, cx: &App) -> bool {
        cx.try_global::<Self>().is_none_or(|usage| usage.is_advertised_at(id, now()))
    }

    fn is_advertised_at(&self, id: &str, now: u64) -> bool {
        let Some(feature) = FEATURES.iter().find(|feature| feature.id == id) else { return false };
        let known = self.features.get(id).copied().unwrap_or_default();
        if now.saturating_sub(known.last_used) > 10 * DAY {
            return true;
        }
        // `isToBeShown`, with hours for the days.
        if known.count >= feature.min_usage_count {
            return false;
        }
        let successive = feature.successive_show * HOUR + u64::from(known.shown_count) * 2;
        match known.last_shown {
            0 => feature.first_show * HOUR + self.first_run < now,
            shown => now.saturating_sub(shown) > successive && now.saturating_sub(known.last_used) > successive,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_000 * DAY;

    fn usage(statistics: Statistics) -> FeatureUsage {
        FeatureUsage { first_run: NOW - DAY, features: [(COMPLETION_REPLACE.to_owned(), statistics)].into() }
    }

    #[test]
    fn tells_about_what_was_never_or_long_not_used() {
        assert!(FeatureUsage::default().is_advertised_at(COMPLETION_REPLACE, NOW));
        let long_ago = Statistics { count: 50, last_used: NOW - 11 * DAY, ..Default::default() };
        assert!(usage(long_ago).is_advertised_at(COMPLETION_REPLACE, NOW));
        assert!(!FeatureUsage::default().is_advertised_at("unknown", NOW));
    }

    #[test]
    fn stops_once_it_is_known_and_waits_between() {
        let known = Statistics { count: 5, last_used: NOW - HOUR, ..Default::default() };
        assert!(!usage(known).is_advertised_at(COMPLETION_REPLACE, NOW));
        let used_once = Statistics { count: 1, last_used: NOW - 9 * HOUR, ..Default::default() };
        assert!(usage(used_once).is_advertised_at(COMPLETION_REPLACE, NOW));
        let just_shown = Statistics { shown_count: 1, last_shown: NOW - 7 * HOUR, ..used_once };
        assert!(!usage(just_shown).is_advertised_at(COMPLETION_REPLACE, NOW));
        let shown_before = Statistics { shown_count: 1, last_shown: NOW - 9 * HOUR, ..used_once };
        assert!(usage(shown_before).is_advertised_at(COMPLETION_REPLACE, NOW));
    }
}
