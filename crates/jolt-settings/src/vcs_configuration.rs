// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/vcs-api/shared/src/com/intellij/openapi/vcs/VcsConfiguration.java.

//! The commit messages that a project keeps: the last ones committed, and those that wait in the fields. And how it commits.

use std::path::Path;

use serde_json::{Value, json};

use crate::ProjectProperties;

/// `SETTINGS_KEY`.
const PROPERTY: &str = "VcsManagerConfiguration";
const MAX_STORED_MESSAGES: usize = 25;
/// `myLastCommitMessages`, the last one last.
const MESSAGES: &str = "MESSAGES";
const LAST_MESSAGE: &str = "LAST_COMMIT_MESSAGE";
const CHUNK_MESSAGE: &str = "LAST_CHUNK_COMMIT_MESSAGE";
/// The comment of the one change list there is (`LocalChangeList.getComment`), which IntelliJ keeps in `ChangeListManager`.
const COMMENT: &str = "COMMENT";
const SHOW_PATCH: &str = "SHOW_PATCH_IN_EXPLORER";

/// What is on or off for a project's commits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommitOption {
    /// "Clear initial commit message": a commit leaves the message empty.
    ClearsMessage,
    ShowsMargin,
    WrapsTyping,
    Reformats,
    OptimizesImports,
    CleansUp,
    AnalyzesCode,
    ChecksTodo,
    /// "Run advanced checks after a commit is done".
    PostponesChecks,
}

impl CommitOption {
    fn key(self) -> &'static str {
        match self {
            Self::ClearsMessage => "CLEAR_INITIAL_COMMIT_MESSAGE",
            Self::ShowsMargin => "USE_COMMIT_MESSAGE_MARGIN",
            Self::WrapsTyping => "WRAP_WHEN_TYPING_REACHES_RIGHT_MARGIN",
            Self::Reformats => "REFORMAT_BEFORE_PROJECT_COMMIT",
            Self::OptimizesImports => "OPTIMIZE_IMPORTS_BEFORE_PROJECT_COMMIT",
            Self::CleansUp => "CHECK_CODE_CLEANUP_BEFORE_PROJECT_COMMIT",
            Self::AnalyzesCode => "CHECK_CODE_SMELLS_BEFORE_PROJECT_COMMIT",
            Self::ChecksTodo => "CHECK_NEW_TODO",
            Self::PostponesChecks => "NON_MODAL_COMMIT_POSTPONE_SLOW_CHECKS",
        }
    }

    pub(crate) fn default(self) -> bool {
        matches!(self, Self::ShowsMargin | Self::AnalyzesCode | Self::ChecksTodo | Self::PostponesChecks)
    }
}

pub fn is_on(root: &Path, option: CommitOption) -> bool {
    read(root)[option.key()].as_bool().unwrap_or_else(|| option.default())
}

pub fn set_on(root: &Path, option: CommitOption, on: bool) {
    if is_on(root, option) != on {
        write(root, option.key(), on.into());
    }
}

/// Whether a patch that was created shows in the system's file manager; none is to ask.
pub fn shows_created_patch(root: &Path) -> Option<bool> {
    read(root)[SHOW_PATCH].as_bool()
}

pub fn set_shows_created_patch(root: &Path, shows: Option<bool>) {
    write(root, SHOW_PATCH, shows.into());
}

fn read(root: &Path) -> Value {
    ProjectProperties::get(root, PROPERTY).filter(Value::is_object).unwrap_or_else(|| json!({}))
}

fn text(root: &Path, key: &str) -> Option<String> {
    Some(read(root)[key].as_str()?.to_owned())
}

/// Writes the project's file only for a new value.
fn write(root: &Path, key: &str, value: Value) {
    let mut saved = read(root);
    if saved[key] != value {
        saved[key] = value;
        ProjectProperties::set(root, PROPERTY, saved);
    }
}

/// `getRecentMessages`, the last one last.
pub fn recent_messages(root: &Path) -> Vec<String> {
    let saved = read(root);
    saved[MESSAGES].as_array().into_iter().flatten().filter_map(|message| Some(message.as_str()?.to_owned())).collect()
}

pub fn has_recent_messages(root: &Path) -> bool {
    read(root)[MESSAGES].as_array().is_some_and(|messages| !messages.is_empty())
}

/// `saveCommitMessage`.
pub fn save_commit_message(root: &Path, message: &str) {
    write(root, LAST_MESSAGE, message.into());
    if !message.trim().is_empty() {
        write(root, MESSAGES, json!(with(recent_messages(root), message)));
    }
}

fn with(mut messages: Vec<String>, message: &str) -> Vec<String> {
    messages.retain(|old| old != message);
    if messages.len() >= MAX_STORED_MESSAGES {
        messages.remove(0);
    }
    messages.push(message.to_owned());
    messages
}

pub fn last_commit_message(root: &Path) -> Option<String> {
    text(root, LAST_MESSAGE)
}

pub fn set_last_commit_message(root: &Path, message: &str) {
    write(root, LAST_MESSAGE, message.into());
}

/// `getTempChunkCommitMessage`: the message in the popup of a change's marker.
pub fn chunk_commit_message(root: &Path) -> String {
    text(root, CHUNK_MESSAGE).unwrap_or_default()
}

pub fn set_chunk_commit_message(root: &Path, message: &str) {
    write(root, CHUNK_MESSAGE, message.into());
}

pub fn change_list_comment(root: &Path) -> String {
    text(root, COMMENT).unwrap_or_default()
}

pub fn set_change_list_comment(root: &Path, comment: &str) {
    write(root, COMMENT, comment.into());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_last_messages() {
        let numbered = |range: std::ops::Range<usize>| range.map(|n| n.to_string()).collect::<Vec<_>>();
        assert_eq!(with(numbered(0..3), "1"), ["0", "2", "1"]);
        let full = with(numbered(0..25), "new");
        assert_eq!((full.len(), full[0].as_str(), full[24].as_str()), (25, "1", "new"));
        // One that is there already pushes none out.
        assert_eq!(with(numbered(0..25), "3").len(), 25);
    }
}
