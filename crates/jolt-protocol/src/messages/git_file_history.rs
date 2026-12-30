//! What Jolt asks about the history of a file: `proto/git_file_history.proto`.

use std::path::PathBuf;

use jolt_vcs_log::{FileInCommit, HistoryHighlight, HistoryQuery};

use crate::WorkerPath;
use crate::messages::GitLogRows;

/// Reads the history of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitFileHistory {
    /// The repository's.
    pub folder: WorkerPath,
    pub query: HistoryQuery,
    /// The view of the history that this one takes the place of.
    pub replaces: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GitFileHistory {
    /// Its number among the views of the log, for [`FindGitLogCommit`](crate::FindGitLogCommit).
    pub view: u64,
    /// All of them.
    pub rows: GitLogRows,
    pub graph_width: usize,
    /// The file in each row's commit.
    pub files: Vec<FileInCommit>,
    /// All paths that the file had, in the order of their colors.
    pub paths: Vec<PathBuf>,
    /// Whether the rows have the graph's edges.
    pub has_graph: bool,
    pub highlight: HistoryHighlight,
}
