// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/FilterModel.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/DateFilterModel.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/ParentFilterModel.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/TextFilterModel.kt

//! What a tab of the log is filtered by, which is kept for the next time that the project is opened.

use gpui::App;
use jolt_settings::LogProperties;
use jolt_settings::log_properties::LogProperty;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};
use jolt_vcs_log::{AppliedText, DateFilter, Filters};

use jolt_util::strings::system_independent;

/// `TextFilterSettings`.
const REGEX: LogProperty = ("TEXT_FILTER_SETTINGS.REGEX", false);
const MATCH_CASE: LogProperty = ("TEXT_FILTER_SETTINGS.MATCH_CASE", false);

/// All that a log is filtered by.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct LogFilters {
    pub filters: Filters,
    pub text: AppliedText,
}

impl LogFilters {
    /// Whether the tab had any (`checkTabHasFilters`).
    pub(crate) fn is_empty(&self) -> bool {
        self.filters.is_empty() && self.text.is_empty()
    }

    /// `getFilterFromProperties`.
    pub(crate) fn kept(properties: &LogProperties, cx: &App) -> Self {
        let values = |filter: &str| properties.filter_values(filter);
        let date = values("date").and_then(|values| {
            let [after, before] = values.as_slice() else { return None };
            let date = DateFilter { after: after.parse().ok(), before: before.parse().ok() };
            Some(date).filter(|date| *date != DateFilter::default())
        });
        let filters = Filters {
            branch: values("branch"),
            user: values("user"),
            date,
            paths: values("structure"),
            root: values("roots")
                .and_then(|values| values.into_iter().next())
                .map(MachinePathBuf::from)
                .filter(|root| crate::files::exists(root, cx))
                .map(|root| crate::git::plain(&root)),
            no_merges: values("parent").is_some(),
        };
        let text = values("text").and_then(|values| values.into_iter().next()).filter(|text| !text.trim().is_empty());
        let text =
            AppliedText { text: text.unwrap_or_default(), is_regex: properties.is_on(REGEX), match_case: properties.is_on(MATCH_CASE) };
        Self { filters, text }
    }

    /// `saveFilterToProperties`.
    pub(crate) fn keep(&self, properties: &LogProperties) {
        let Self { filters, text } = self;
        let keep = |filter: &str, values: Option<Vec<String>>| {
            if properties.filter_values(filter) != values {
                properties.set_filter_values(filter, values.as_deref());
            }
        };
        let time = |time: Option<i64>| time.map(|time| time.to_string()).unwrap_or_default();
        keep("branch", filters.branch.clone());
        keep("user", filters.user.clone());
        keep("date", filters.date.map(|date| vec![time(date.after), time(date.before)]));
        keep("structure", filters.paths.clone());
        keep("roots", filters.root.as_deref().map(|root| vec![system_independent(MachinePath::new(root))]));
        // `VcsLogFilterObject.noMerges`: any number of parents up to one.
        keep("parent", filters.no_merges.then(|| vec!["null".to_owned(), "1".to_owned()]));
        keep("text", (!text.is_empty()).then(|| vec![text.text.clone()]));
        for (option, on) in [(REGEX, text.is_regex), (MATCH_CASE, text.match_case)] {
            if properties.is_on(option) != on {
                properties.turn(option, on);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use jolt_util::machine_path::MachinePath;

    use super::*;

    #[gpui::test]
    fn what_is_kept_comes_back(cx: &mut gpui::TestAppContext) {
        let kept = |properties: &LogProperties| cx.update(|cx| LogFilters::kept(properties, cx));
        let root = MachinePath::new("/kept-filters-of-a-test");
        jolt_settings::ProjectProperties::keep_in_memory(root);
        let [log, tab] = [LogProperties::of_log(root), LogProperties::of_tab(root, 1)];
        let none = LogFilters::default();
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(kept(&tab), none);
        let some = LogFilters {
            filters: Filters {
                branch: Some(vec!["main".into(), "-old".into()]),
                user: Some(vec!["*".into()]),
                date: Some(DateFilter { after: Some(1_700_000_000_000), before: None }),
                paths: Some(vec!["src/".into(), "a.txt".into()]),
                root: Some(folder.path().to_owned()),
                no_merges: true,
            },
            text: AppliedText { text: "a|b".into(), is_regex: true, match_case: true },
        };
        some.keep(&tab);
        assert_eq!((kept(&tab), kept(&log)), (some, none.clone()));
        none.keep(&tab);
        assert_eq!(kept(&tab), none);
        assert!(kept(&tab).is_empty());
    }
}
