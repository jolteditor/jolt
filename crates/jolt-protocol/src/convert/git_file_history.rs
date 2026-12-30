//! Those of `proto/git_file_history.proto`.

use jolt_vcs_log::{FileInCommit, HistoryError, HistoryHighlight, HistoryQuery};

use super::{Field, NOT_KNOWN, Unknown, read};
use crate::messages::{GitFileHistory, ReadGitFileHistory};
use crate::wire;

values! {
    HistoryHighlight = GitFileHistoryHighlight {
        None = None,
        CurrentBranch = CurrentBranch,
        Revision = Revision,
    }
}

messages! {
    ReadGitFileHistory = ReadGitFileHistory { folder, query, replaces }
    HistoryQuery = GitFileHistoryQuery { path, revision, branches, known_paths, is_start }
    GitFileHistory = GitFileHistory { view, rows, graph_width, files, paths, has_graph, highlight }
    FileInCommit = GitFileInCommit { path, is_deleted, is_in_revision }
}

impl Field<wire::ReadGitFileHistoryAnswer> for Result<GitFileHistory, HistoryError> {
    fn into_wire(self) -> wire::ReadGitFileHistoryAnswer {
        use wire::read_git_file_history_answer::Result;
        let result = match self {
            Ok(history) => Result::History(history.into_wire()),
            Err(HistoryError::UnsupportedFilter(filter)) => Result::UnsupportedFilter(filter),
            Err(HistoryError::Git(error)) => Result::Error(error),
        };
        wire::ReadGitFileHistoryAnswer { result: Some(result) }
    }

    fn from_wire(wire: wire::ReadGitFileHistoryAnswer) -> Result<Self, Unknown> {
        use wire::read_git_file_history_answer::Result;
        Ok(match wire.result.ok_or(NOT_KNOWN)? {
            Result::History(history) => Ok(read(history, "history")?),
            Result::UnsupportedFilter(filter) => Err(HistoryError::UnsupportedFilter(filter)),
            Result::Error(error) => Err(HistoryError::Git(error)),
        })
    }
}
