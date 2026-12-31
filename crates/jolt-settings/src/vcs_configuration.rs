// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/vcs-api/shared/src/com/intellij/openapi/vcs/VcsConfiguration.java.

//! The commit messages that a project keeps: the last ones committed, and those that wait in the fields. And what its version
//! control does, and asks before.

use jolt_util::machine_path::MachinePath;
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
/// A property of its own.
const UPDATE_OPTIONS: &str = "vcs.update.show.options";

/// What is on or off for a project's version control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VcsOption {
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
    /// "Apply to files created outside".
    AddsExternalFiles,
    /// "Highlight directories that contain modified files in the Project tree".
    ShowsDirtyFolders,
    /// "Check for conflicts with the server".
    ChecksServer,
    /// "Highlight files changed in the last days" (`VcsContentAnnotationSettings.isShow`).
    ShowsRecentlyChanged,
    /// "Restore workspace when switching branches".
    RestoresWorkspace,
    LimitsHistory,
    /// "Ask for confirmation to drop commits" (`GitVcsApplicationSettings.isShowDropCommitDialog`, which all projects share there).
    AsksToDropCommits,
}

impl VcsOption {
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
            Self::AddsExternalFiles => "ADD_EXTERNAL_FILES_SILENTLY",
            Self::ShowsDirtyFolders => "SHOW_DIRTY_RECURSIVELY",
            Self::ChecksServer => "CHECK_LOCALLY_CHANGED_CONFLICTS_IN_BACKGROUND",
            Self::ShowsRecentlyChanged => "SHOW_RECENTLY_CHANGED",
            Self::RestoresWorkspace => "RELOAD_CONTEXT",
            Self::LimitsHistory => "LIMIT_HISTORY",
            Self::AsksToDropCommits => "SHOW_DROP_COMMIT_DIALOG",
        }
    }

    pub(crate) fn default(self) -> bool {
        use VcsOption::*;
        matches!(self, ShowsMargin | AnalyzesCode | ChecksTodo | PostponesChecks | RestoresWorkspace | LimitsHistory | AsksToDropCommits)
    }
}

pub fn is_on(root: &MachinePath, option: VcsOption) -> bool {
    read(root)[option.key()].as_bool().unwrap_or_else(|| option.default())
}

pub fn set_on(root: &MachinePath, option: VcsOption, on: bool) {
    if is_on(root, option) != on {
        write(root, option.key(), on.into());
    }
}

/// How much of something goes with an option.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VcsNumber {
    /// Minutes between the checks of [`VcsOption::ChecksServer`].
    ServerInterval,
    /// Days for [`VcsOption::ShowsRecentlyChanged`].
    RecentDays,
    /// Rows for [`VcsOption::LimitsHistory`].
    HistoryRows,
}

impl VcsNumber {
    fn key(self) -> &'static str {
        match self {
            Self::ServerInterval => "CHANGED_ON_SERVER_INTERVAL",
            Self::RecentDays => "RECENTLY_CHANGED_DAYS",
            Self::HistoryRows => "MAXIMUM_HISTORY_ROWS",
        }
    }

    pub fn default(self) -> i64 {
        match self {
            Self::ServerInterval => 60,
            // `VcsContentAnnotationSettings.ourMaxDays`.
            Self::RecentDays => 31,
            Self::HistoryRows => 1000,
        }
    }
}

pub fn number(root: &MachinePath, number: VcsNumber) -> i64 {
    read(root)[number.key()].as_i64().unwrap_or_else(|| number.default())
}

pub fn set_number(root: &MachinePath, which: VcsNumber, value: i64) {
    if number(root, which) != value {
        write(root, which.key(), value.into());
    }
}

/// What is asked about new or deleted files (`VcsConfiguration.StandardConfirmation`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileQuestion {
    /// Whether to add those that were created.
    Add,
    /// Whether to remove those that were deleted.
    Remove,
}

/// Whether to ask (`VcsShowConfirmationOption.Value`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Confirmation {
    #[default]
    Ask,
    /// `DO_ACTION_SILENTLY`.
    Always,
    /// `DO_NOTHING_SILENTLY`.
    Never,
}

impl Confirmation {
    /// In IntelliJ's order.
    pub const ALL: [Self; 3] = [Self::Ask, Self::Never, Self::Always];
}

impl FileQuestion {
    fn key(self) -> &'static str {
        match self {
            Self::Add => "ADD_CONFIRMATION",
            Self::Remove => "REMOVE_CONFIRMATION",
        }
    }
}

pub fn confirmation(root: &MachinePath, question: FileQuestion) -> Confirmation {
    match read(root)[question.key()].as_bool() {
        None => Confirmation::Ask,
        Some(true) => Confirmation::Always,
        Some(false) => Confirmation::Never,
    }
}

pub fn set_confirmation(root: &MachinePath, question: FileQuestion, confirmation: Confirmation) {
    let value = match confirmation {
        Confirmation::Ask => None,
        Confirmation::Always => Some(true),
        Confirmation::Never => Some(false),
    };
    if confirmation != self::confirmation(root, question) {
        write(root, question.key(), value.into());
    }
}

/// Whether Update Project shows its options first (`VcsConfiguration.StandardOption.UPDATE`).
pub fn shows_update_options(root: &MachinePath) -> bool {
    ProjectProperties::get(root, UPDATE_OPTIONS).and_then(|value| value.as_bool()).unwrap_or(true)
}

pub fn set_shows_update_options(root: &MachinePath, shows: bool) {
    if shows_update_options(root) != shows {
        ProjectProperties::set(root, UPDATE_OPTIONS, shows.into());
    }
}

/// Whether a patch that was created shows in the system's file manager; none is to ask.
pub fn shows_created_patch(root: &MachinePath) -> Option<bool> {
    read(root)[SHOW_PATCH].as_bool()
}

pub fn set_shows_created_patch(root: &MachinePath, shows: Option<bool>) {
    write(root, SHOW_PATCH, shows.into());
}

fn read(root: &MachinePath) -> Value {
    ProjectProperties::get(root, PROPERTY).filter(Value::is_object).unwrap_or_else(|| json!({}))
}

/// A message that is being written, which every worktree has its own of.
fn draft(root: &MachinePath, key: &str) -> Option<String> {
    Some(ProjectProperties::get_own(root, PROPERTY)?[key].as_str()?.to_owned())
}

fn write_draft(root: &MachinePath, key: &str, text: &str) {
    if draft(root, key).as_deref() != Some(text) {
        let mut saved = ProjectProperties::get_own(root, PROPERTY).filter(Value::is_object).unwrap_or_else(|| json!({}));
        saved[key] = text.into();
        ProjectProperties::set_own(root, PROPERTY, saved);
    }
}

/// Writes the project's file only for a new value.
fn write(root: &MachinePath, key: &str, value: Value) {
    let mut saved = read(root);
    if saved[key] != value {
        saved[key] = value;
        ProjectProperties::set(root, PROPERTY, saved);
    }
}

/// `getRecentMessages`, the last one last.
pub fn recent_messages(root: &MachinePath) -> Vec<String> {
    let saved = read(root);
    saved[MESSAGES].as_array().into_iter().flatten().filter_map(|message| Some(message.as_str()?.to_owned())).collect()
}

pub fn has_recent_messages(root: &MachinePath) -> bool {
    read(root)[MESSAGES].as_array().is_some_and(|messages| !messages.is_empty())
}

/// `saveCommitMessage`.
pub fn save_commit_message(root: &MachinePath, message: &str) {
    write_draft(root, LAST_MESSAGE, message);
    if !message.trim().is_empty() {
        write(root, MESSAGES, json!(with(recent_messages(root), message)));
    }
}

/// `replaceMessage`: a commit has another message now.
pub fn replace_commit_message(root: &MachinePath, old: &str, new: &str) {
    if last_commit_message(root).as_deref() == Some(old) {
        set_last_commit_message(root, new);
    }
    write(root, MESSAGES, json!(replaced(recent_messages(root), old, new)));
}

fn replaced(mut messages: Vec<String>, old: &str, new: &str) -> Vec<String> {
    if !messages.iter().any(|message| message == old) {
        return with(messages, new);
    }
    // The new one may be there already.
    messages.retain(|message| message != new);
    messages.iter_mut().filter(|message| *message == old).for_each(|message| *message = new.to_owned());
    messages
}

fn with(mut messages: Vec<String>, message: &str) -> Vec<String> {
    messages.retain(|old| old != message);
    if messages.len() >= MAX_STORED_MESSAGES {
        messages.remove(0);
    }
    messages.push(message.to_owned());
    messages
}

pub fn last_commit_message(root: &MachinePath) -> Option<String> {
    draft(root, LAST_MESSAGE)
}

pub fn set_last_commit_message(root: &MachinePath, message: &str) {
    write_draft(root, LAST_MESSAGE, message);
}

/// `getTempChunkCommitMessage`: the message in the popup of a change's marker.
pub fn chunk_commit_message(root: &MachinePath) -> String {
    draft(root, CHUNK_MESSAGE).unwrap_or_default()
}

pub fn set_chunk_commit_message(root: &MachinePath, message: &str) {
    write_draft(root, CHUNK_MESSAGE, message);
}

pub fn change_list_comment(root: &MachinePath) -> String {
    draft(root, COMMENT).unwrap_or_default()
}

pub fn set_change_list_comment(root: &MachinePath, comment: &str) {
    write_draft(root, COMMENT, comment);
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
        let old = ["a", "b", "c"].map(str::to_owned).to_vec();
        assert_eq!(replaced(old.clone(), "b", "new"), ["a", "new", "c"]);
        assert_eq!(replaced(old.clone(), "b", "c"), ["a", "c"]);
        assert_eq!(replaced(old, "x", "a"), ["b", "c", "a"]);
        // One that is there already pushes none out.
        assert_eq!(with(numbered(0..25), "3").len(), 25);
    }
}
