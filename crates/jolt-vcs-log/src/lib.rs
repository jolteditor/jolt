//! The log of a repository (`platform/vcs-log`): the graph of all its commits, how a table shows them, and which of them filters
//! let through. It knows nothing of the UI.

pub mod filters;
pub mod graph;
pub mod text_filter;
pub mod users;

mod file_history;
mod filterer;
mod graph_sort;
mod known_commits;
mod permanent_graph;
mod refs;
mod shown_log;
#[cfg(test)]
mod test_support;
mod whole_log;

pub use file_history::{FileInCommit, HistoryError, HistoryHighlight, HistoryQuery, ShownHistory};
pub use filterer::{AppliedText, CommitCount, Filtered, LogFilterer};
pub use filters::{BranchFilter, DateFilter, Filters};
pub use known_commits::KnownCommits;
pub use permanent_graph::{Collapsed, GraphBuilder, GraphKind, GraphOptions, PermanentGraph, VisibleGraph};
pub use refs::{LabelKey, LogRefs, labels_cmp};
pub use shown_log::{CommitPlace, KeptRows, LogQuery, LogRow, Person, ShortCommit, ShownCommits, ShownLog, ranges};
pub use text_filter::TextFilter;
pub use users::{User, UserResolver};
pub use whole_log::{NotLinear, Read, Users, WholeLog, read_all, read_recent};
