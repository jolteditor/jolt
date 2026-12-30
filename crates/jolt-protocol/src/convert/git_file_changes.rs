//! Those of `proto/git_file_changes.proto`.

use super::{Field, Unknown, read};
use crate::messages::{FindGitFileChanges, GitFile, GitFileChanges, GitMovedFile, MovedPath, TellGitOfFiles};
use crate::wire;

messages! {
    FindGitFileChanges = FindGitFileChanges { folder, created, deleted, moved }
    TellGitOfFiles = TellGitOfFiles { folder, added, as_empty, deleted, changed_case }
}

wrapped! {
    GitFileChanges = FindGitFileChangesAnswer { changes }
    bool = TellGitOfFilesAnswer { is_done }
}

messages! {
    MovedPath = MovedPath { from, to }
    GitFileChanges = GitFileChanges { added, deleted, moved, changed_case }
    GitFile = GitFile { repository, path }
    GitMovedFile = GitMovedFile { from, to }
}
