// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/diff/impl/ContentRevisionLabelProvider.kt
// - platform/vcs-api/src/com/intellij/vcsUtil/VcsUtil.java (trimCommitMessageToSaneSize)
// - plugins/git4idea/backend/src/diff/GitDiffRevisionMetadataProvider.kt

//! What the tooltip of a revision in a comparison's title tells of its commit.

use std::collections::HashMap;

use crate::git::Repository;
use gpui::{App, Global, SharedString, Task};
use jolt_git::Commit;
use jolt_ui::notification_balloon::escape_html;
use jolt_ui::popup_menu::ActionTexts;
use jolt_util::machine_path::MachinePathBuf;

/// `VcsUtil.MAX_COMMIT_MESSAGE_LENGTH` and `MAX_COMMIT_MESSAGE_LINES`.
const MAX_LENGTH: usize = 50_000;
const MAX_LINES: usize = 3000;

/// The tooltips read so far, by the commits' hashes.
#[derive(Default)]
struct RevisionTooltips(HashMap<String, SharedString>);

impl Global for RevisionTooltips {}

/// The tooltip of the commit `hash` of the repository that `path` is in, none if git doesn't tell it.
pub(crate) fn read(hash: &str, path: MachinePathBuf, cx: &mut App) -> Task<Option<SharedString>> {
    if let Some(known) = cx.default_global::<RevisionTooltips>().0.get(hash) {
        return Task::ready(Some(known.clone()));
    }
    let hash = hash.to_owned();
    let of_hash = hash.clone();
    let repository = Repository::discover(&path, cx);
    cx.spawn(async move |cx| {
        let commit = repository?.commit_with(&of_hash).await.ok()??;
        cx.update(|cx| {
            let text = tooltip(&commit, cx)?;
            cx.default_global::<RevisionTooltips>().0.insert(hash, text.clone());
            Some(text)
        })
    })
}

fn tooltip(commit: &Commit, cx: &App) -> Option<SharedString> {
    let cut = "\n\n... The commit message is too long and was truncated by Jolt\u{2026}";
    let message = match sane_length(&commit.message) {
        Some(end) => format!("{}{cut}", &commit.message[..end]),
        None => commit.message.clone(),
    };
    let arguments = [
        crate::change_diff::short_hash(&commit.hash).to_owned(),
        escape_html(&message).replace('\n', "<br/>"),
        escape_html(&commit.author),
        jolt_ui::date_format::date_time(commit.commit_time),
    ];
    let arguments = arguments.each_ref().map(String::as_str);
    ActionTexts::message("messages.VcsBundle", "diff.title.revision.tooltip", &arguments, cx)
}

/// Where a message that is too long to show ends.
fn sane_length(message: &str) -> Option<usize> {
    let line = message.match_indices('\n').nth(MAX_LINES - 1).map(|(at, _)| at);
    if let Some(at) = line.filter(|at| *at < MAX_LENGTH) {
        return Some(at);
    }
    (message.len() > MAX_LENGTH + 50).then(|| message.floor_char_boundary(MAX_LENGTH))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_very_long_messages_are_cut() {
        assert_eq!(sane_length("one\ntwo\n"), None);
        assert_eq!(sane_length(&"a\n".repeat(MAX_LINES)), Some(2 * MAX_LINES - 1));
        assert_eq!(sane_length(&"a".repeat(MAX_LENGTH + 50)), None);
        assert_eq!(sane_length(&"\u{e9}".repeat(MAX_LENGTH)), Some(MAX_LENGTH));
        assert_eq!(sane_length(&format!("x{}", "\u{e9}".repeat(MAX_LENGTH))), Some(MAX_LENGTH - 1));
    }
}
