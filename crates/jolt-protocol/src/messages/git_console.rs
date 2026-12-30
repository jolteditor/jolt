//! What Jolt asks about the Git console: `proto/git_console.proto`.

use crate::WorkerPath;

/// Tells what git does in a project's repositories from now on: its commands and what they print. Every answer has the lines since
/// the one before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchGitConsole {
    pub folder: WorkerPath,
}
