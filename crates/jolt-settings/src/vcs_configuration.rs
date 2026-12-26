// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/vcs-api/shared/src/com/intellij/openapi/vcs/VcsConfiguration.java.

//! The commit messages that a project keeps: the last ones committed, and those that wait in the fields.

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
const CLEARS_MESSAGE: &str = "CLEAR_INITIAL_COMMIT_MESSAGE";
/// The comment of the one change list there is (`LocalChangeList.getComment`), which IntelliJ keeps in `ChangeListManager`.
const COMMENT: &str = "COMMENT";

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

/// "Clear initial commit message": a commit leaves the message empty.
pub fn clears_initial_message(root: &Path) -> bool {
    read(root)[CLEARS_MESSAGE].as_bool().unwrap_or_default()
}

pub fn set_clears_initial_message(root: &Path, clears: bool) {
    write(root, CLEARS_MESSAGE, clears.into());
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
