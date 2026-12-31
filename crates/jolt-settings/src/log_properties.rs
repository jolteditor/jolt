// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/table/column/VcsLogColumnUtil.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/table/column/VcsLogDefaultColumn.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/history/FileHistoryUiProperties.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/VcsLogApplicationSettings.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/VcsLogProjectTabsProperties.kt
// - plugins/git4idea/backend/src/update/GitUpdateProjectInfoLogProperties.java

//! What is kept of the look of Git's log and of the histories of files: the columns of their tables, with their order and
//! widths, and which of their parts show.

use gpui::{App, Global};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};
use serde_json::Value;

use crate::{AppProperties, ProjectProperties};

/// The columns of a table of commits after its root column (`VcsLogDefaultColumn`): the commit with the graph, its author, its
/// hash and its date; and git's own (`GitCommitSignatureStatusProvider`), whether its signature is good.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LogColumn {
    Commit,
    Author,
    Hash,
    Date,
    Signature,
}

impl LogColumn {
    /// `VcsLogColumnManager.defaultColumns`, without the root column, and git's.
    pub const ALL: [Self; 5] = [Self::Commit, Self::Author, Self::Date, Self::Hash, Self::Signature];
    /// Those that can be hidden (`getDynamicColumns`), as they are offered.
    pub const OPTIONAL: [Self; 4] = [Self::Author, Self::Hash, Self::Date, Self::Signature];

    /// `VcsLogDefaultColumn.id`.
    pub fn id(self) -> &'static str {
        match self {
            Self::Commit => "Default.Subject",
            Self::Author => "Default.Author",
            Self::Hash => "Default.Hash",
            Self::Date => "Default.Date",
            Self::Signature => "Git.CommitSignature",
        }
    }

    pub fn by_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|column| column.id() == id)
    }

    /// The bundle and the key of its name.
    pub fn name(self) -> (&'static str, &'static str) {
        const LOG: &str = "messages.VcsLogBundle";
        match self {
            Self::Commit => (LOG, "vcs.log.column.subject"),
            Self::Author => (LOG, "vcs.log.column.author"),
            Self::Hash => (LOG, "vcs.log.column.hash"),
            Self::Date => (LOG, "vcs.log.column.date"),
            Self::Signature => ("messages.GitBundle", "column.name.commit.signature"),
        }
    }

    /// `isDynamic`: sized from its data, and resizable to a stored width.
    pub fn is_dynamic(self) -> bool {
        self != Self::Commit
    }

    pub fn is_resizable(self) -> bool {
        self != Self::Signature
    }

    /// `VcsLogCellRenderer.PreferredWidth.Fixed`: its width doesn't come from the rows. It is worked out with each layout, as a gap
    /// comes with the column's place.
    pub fn has_fixed_width(self) -> bool {
        matches!(self, Self::Hash | Self::Signature)
    }
}

const COLUMN_ORDER: &str = "COLUMN_ID_ORDER";

/// A part or look that is on or off, and what it is at first.
pub type LogProperty = (&'static str, bool);

/// `CommonUiProperties.SHOW_ROOT_NAMES`: the names of the files beside their stripe.
pub const SHOW_FILE_NAMES: LogProperty = ("SHOW_ROOT_NAMES", false);
/// Those of the histories (`FileHistoryUiProperties.State`): the details, the comparison, and whether that is below the commits
/// rather than beside them.
pub const HISTORY_DETAILS: LogProperty = ("SHOW_DETAILS", false);
pub const HISTORY_DIFF_PREVIEW: LogProperty = ("SHOW_DIFF_PREVIEW", true);
pub const HISTORY_PREVIEW_AT_THE_BOTTOM: LogProperty = ("DIFF_PREVIEW_VERTICAL_SPLIT", false);

fn visibility(column: LogColumn) -> String {
    format!("Table.{}.ColumnIdVisibility", column.id())
}

fn width(column: LogColumn) -> String {
    format!("Table.{}.ColumnIdWidth", column.id())
}

const LOG: &str = "Vcs.Log";
/// The numbers of the log's further tabs, in their order (`OPEN_GENERIC_TABS`).
const OPEN_TABS: &str = "Vcs.Log.Open.Tabs";

/// The properties of a tab of the log or of the histories (`VcsLogUiProperties`).
#[derive(Clone, Debug)]
pub struct LogProperties {
    project_root: MachinePathBuf,
    prefix: String,
    default_order: &'static [LogColumn],
    /// Whether all projects and tabs have the same columns, kept under [`LOG`].
    shares_columns: bool,
}

impl LogProperties {
    /// Those of the log (`VcsLogUiPropertiesImpl`), whose columns all projects share (`VcsLogApplicationSettings`), but not
    /// their widths.
    pub fn of_log(project_root: &MachinePath) -> Self {
        const ORDER: &[LogColumn] = &[LogColumn::Commit, LogColumn::Author, LogColumn::Date];
        Self { project_root: project_root.to_owned(), prefix: LOG.to_owned(), default_order: ORDER, shares_columns: true }
    }

    /// Those of a further tab of the log, by its number.
    pub fn of_tab(project_root: &MachinePath, number: u64) -> Self {
        Self { prefix: format!("{LOG}.Tab.{number}"), ..Self::of_log(project_root) }
    }

    /// Those that the tabs with the commits of updates share (`GitUpdateProjectInfoLogProperties`).
    pub fn of_updates(project_root: &MachinePath) -> Self {
        Self { prefix: "Git.Update.Project.Info.Tabs.Properties".to_owned(), ..Self::of_log(project_root) }
    }

    /// The numbers of the log's further tabs.
    pub fn open_tabs(project_root: &MachinePath) -> Vec<u64> {
        let kept = ProjectProperties::get_own(project_root, OPEN_TABS);
        kept.as_ref().and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_u64).collect()
    }

    /// Keeps which further tabs the log has.
    pub fn set_open_tabs(project_root: &MachinePath, numbers: &[u64]) {
        ProjectProperties::set_own(project_root, OPEN_TABS, numbers.into());
    }

    /// Forgets everything, as the tab was closed (`resetState`).
    pub fn forget(&self) {
        ProjectProperties::remove_all_own(&self.project_root, &format!("{}.", self.prefix));
    }

    /// Those of the histories of files (`FileHistoryUiProperties`).
    pub fn of_histories(project_root: &MachinePath) -> Self {
        const ORDER: &[LogColumn] = &[LogColumn::Author, LogColumn::Date, LogColumn::Commit];
        let prefix = "Vcs.Log.History.Properties".to_owned();
        Self { project_root: project_root.to_owned(), prefix, default_order: ORDER, shares_columns: false }
    }

    fn get(&self, name: &str) -> Option<Value> {
        ProjectProperties::get_own(&self.project_root, &format!("{}.{name}", self.prefix))
    }

    fn set(&self, name: &str, value: impl Into<Value>) {
        ProjectProperties::set_own(&self.project_root, &format!("{}.{name}", self.prefix), value.into());
    }

    /// A property that is a list of texts, if it is set.
    pub fn texts(&self, name: &str) -> Option<Vec<String>> {
        serde_json::from_value(self.get(name)?).ok()
    }

    pub fn set_texts<Text: AsRef<str>>(&self, name: &str, texts: Option<&[Text]>) {
        self.set(name, texts.map(|texts| texts.iter().map(|text| text.as_ref().to_owned()).collect::<Vec<_>>()));
    }

    /// `getFilterValues`: the values that a filter is set to, by its name (`VcsLogFilterCollection`'s keys).
    pub fn filter_values(&self, filter: &str) -> Option<Vec<String>> {
        self.texts(&format!("FILTERS.{filter}")).filter(|values| !values.is_empty())
    }

    /// `saveFilterValues`.
    pub fn set_filter_values(&self, filter: &str, values: Option<&[String]>) {
        self.set_texts(&format!("FILTERS.{filter}"), values);
    }

    /// The groups of values that a filter had lately, newest first (`getRecentlyFilteredGroups`).
    pub fn recent_groups(&self, filter: &str) -> Vec<Vec<String>> {
        let kept = self.get(&format!("RECENT_FILTERS.{filter}"));
        kept.and_then(|groups| serde_json::from_value(groups).ok()).unwrap_or_default()
    }

    /// `addRecentlyFilteredGroup`: the values first, once.
    pub fn add_recent_group(&self, filter: &str, values: Vec<String>) {
        /// `RECENTLY_FILTERED_VALUES_LIMIT`.
        const LIMIT: usize = 10;
        let mut groups = self.recent_groups(filter);
        groups.retain(|group| *group != values);
        groups.insert(0, values);
        groups.truncate(LIMIT);
        self.set(&format!("RECENT_FILTERS.{filter}"), groups);
    }

    pub fn is_on(&self, (name, default): LogProperty) -> bool {
        self.get(name).and_then(|value| value.as_bool()).unwrap_or(default)
    }

    /// Turns the option over.
    pub fn toggle(&self, property: LogProperty) {
        self.turn(property, !self.is_on(property));
    }

    pub fn turn(&self, (name, _): LogProperty, on: bool) {
        self.set(name, on);
    }

    fn of_columns(&self, name: &str) -> Option<Value> {
        if self.shares_columns { AppProperties::get(&format!("{LOG}.{name}")) } else { self.get(name) }
    }

    fn set_of_columns(&self, name: &str, value: impl Into<Value>) {
        if self.shares_columns {
            AppProperties::set(&format!("{LOG}.{name}"), value.into());
        } else {
            self.set(name, value);
        }
    }

    fn order(&self) -> Vec<LogColumn> {
        let kept = self.of_columns(COLUMN_ORDER).and_then(|value| {
            let order: Vec<LogColumn> = value.as_array()?.iter().filter_map(|id| LogColumn::by_id(id.as_str()?)).collect();
            Some(order).filter(|order| !order.is_empty())
        });
        kept.unwrap_or_else(|| self.default_order.to_vec())
    }

    /// `isColumnVisible`: as chosen, else if it has a place in the order. The commits always show.
    pub fn is_visible(&self, column: LogColumn) -> bool {
        let chosen = || self.of_columns(&visibility(column)).and_then(|value| value.as_bool());
        column == LogColumn::Commit || chosen().unwrap_or_else(|| self.order().contains(&column))
    }

    /// `getColumnsOrder`: the columns that show, in the order kept, then those that it lacks.
    pub fn columns(&self) -> Vec<LogColumn> {
        let mut columns: Vec<LogColumn> = Vec::new();
        for column in self.order().into_iter().chain(LogColumn::ALL) {
            if self.is_visible(column) && !columns.contains(&column) {
                columns.push(column);
            }
        }
        columns
    }

    pub fn set_order(&self, columns: &[LogColumn]) {
        self.set_of_columns(COLUMN_ORDER, columns.iter().map(|column| column.id()).collect::<Vec<_>>());
    }

    /// Hides a column, or shows it as the last one (`addColumn`, `removeColumn`).
    pub fn show_column(&self, column: LogColumn, shown: bool) {
        let mut columns = self.columns();
        columns.retain(|other| *other != column);
        if shown {
            columns.push(column);
        }
        self.set_of_columns(&visibility(column), shown);
        self.set_order(&columns);
    }

    /// The width that a column was given with the mouse.
    pub fn width(&self, column: LogColumn) -> Option<f32> {
        let width = self.get(&width(column))?.as_f64()?;
        (width >= 0.).then_some(width as f32)
    }

    pub fn set_width(&self, column: LogColumn, given: Option<f32>) {
        self.set(&width(column), given.unwrap_or(-1.));
    }

    /// Tells all that show something with properties that some were changed (`PropertiesChangeListener`).
    pub fn tell_changed(cx: &mut App) {
        cx.set_global(LogPropertiesChanged);
    }
}

/// Set whenever [`LogProperties`] were changed, for those that follow them.
pub struct LogPropertiesChanged;

impl Global for LogPropertiesChanged {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_columns() {
        use LogColumn::{Author, Commit, Date, Hash, Signature};
        let root = MachinePath::new("/log-properties-of-a-test");
        ProjectProperties::keep_in_memory(root);
        let history = LogProperties::of_histories(root);
        let log = LogProperties { shares_columns: false, ..LogProperties::of_log(root) };
        assert_eq!(history.columns(), [Author, Date, Commit]);
        history.show_column(Hash, true);
        assert_eq!(history.columns(), [Author, Date, Commit, Hash]);
        history.show_column(Author, false);
        assert_eq!(history.columns(), [Date, Commit, Hash]);
        history.set_order(&[Hash, Date, Commit]);
        history.show_column(Author, true);
        assert_eq!(history.columns(), [Hash, Date, Commit, Author], "shown again as the last one");
        // One that shows without a place goes after the others.
        history.set_order(&[Date, Commit]);
        assert_eq!(history.columns(), [Date, Commit, Author, Hash]);
        assert_eq!(log.columns(), [Commit, Author, Date]);
        log.show_column(Signature, true);
        assert_eq!(log.columns(), [Commit, Author, Date, Signature]);
    }

    #[test]
    fn a_tab_has_its_own() {
        let root = MachinePath::new("/log-properties-of-tabs");
        ProjectProperties::keep_in_memory(root);
        assert_eq!(LogProperties::open_tabs(root), [0; 0]);
        LogProperties::set_open_tabs(root, &[1, 12]);
        assert_eq!(LogProperties::open_tabs(root), [1, 12]);
        let [log, first, twelfth] = [LogProperties::of_log(root), LogProperties::of_tab(root, 1), LogProperties::of_tab(root, 12)];
        for (number, properties) in [&log, &first, &twelfth].into_iter().enumerate() {
            properties.set_texts("FILTER", Some(&[number.to_string()]));
        }
        first.forget();
        assert_eq!(first.texts("FILTER"), None);
        assert_eq!((log.texts("FILTER"), twelfth.texts("FILTER")), (Some(vec!["0".into()]), Some(vec!["2".into()])));
        log.set_texts::<&str>("FILTER", None);
        assert_eq!(log.texts("FILTER"), None);
    }

    #[test]
    fn recent_groups_come_newest_first() {
        let root = MachinePath::new("/log-properties-of-recent-groups");
        ProjectProperties::keep_in_memory(root);
        let log = LogProperties::of_log(root);
        for name in 0..12 {
            log.add_recent_group("user", vec![name.to_string()]);
        }
        log.add_recent_group("user", vec!["5".into()]);
        assert_eq!(log.recent_groups("user").concat(), ["5", "11", "10", "9", "8", "7", "6", "4", "3", "2"]);
        assert!(log.recent_groups("branch").is_empty());
    }
}
