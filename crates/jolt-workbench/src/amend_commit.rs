// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/vcs/commit/AmendCommitHandlerImpl.kt
// - platform/vcs-impl/src/com/intellij/vcs/commit/NonModalAmendCommitHandler.kt

//! The commit message while a commit is amended: the last commit's takes the place of the one written, which comes back when
//! amending is switched off, unless the message was changed.

use std::path::Path;

use gpui::{App, Entity, Focusable as _, Window};
use jolt_editor::Editor;
use jolt_git::Repository;
use jolt_settings::vcs_configuration::save_commit_message;

use crate::commit_message::{message_text, set_message};

/// `StringUtil.equalsIgnoreWhitespaces`.
fn same_words(a: &str, b: &str) -> bool {
    a.chars().filter(|c| !c.is_whitespace()).eq(b.chars().filter(|c| !c.is_whitespace()))
}

/// `AmendData`: the message from before, and the last commit's.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct AmendData(Option<(String, String)>);

impl AmendData {
    /// What to show instead of `current` as amending is switched on (`setAmendMessage`) or off (`restoreBeforeAmendMessage`).
    fn replacement(&mut self, amend: bool, current: String, last: impl FnOnce() -> Option<String>) -> Option<String> {
        if !amend {
            return self.0.take().filter(|(_, amended)| *amended == current).map(|(before, _)| before);
        }
        let last = last().filter(|last| !last.trim().is_empty() && !same_words(&current, last))?;
        self.0 = Some((current, last.clone()));
        Some(last)
    }

    /// `amendCommitModeToggled`, with `setCommitMessageAndFocus`: all of the message is selected. Both messages go into the
    /// history of the project at `root`.
    pub fn toggled(
        &mut self,
        amend: bool,
        root: &Path,
        repository: Option<&Repository>,
        message: &Entity<Editor>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let last = || repository.and_then(|repository| repository.last_commit_message().ok());
        let current = message_text(message, cx);
        let Some(text) = self.replacement(amend, current.clone(), last) else { return };
        if amend {
            save_commit_message(root, &current);
        }
        // `AbstractCommitWorkflowHandler.setCommitMessage`.
        save_commit_message(root, &text);
        set_message(message, &text, cx);
        message.update(cx, |editor, cx| editor.select_all_around_caret(cx));
        message.focus_handle(cx).focus(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_message_from_before() {
        let last = || Some("Fix it\n\nnow".to_owned());
        let mut data = AmendData::default();
        assert_eq!(data.replacement(true, "draft".into(), last).as_deref(), Some("Fix it\n\nnow"));
        assert_eq!(data.replacement(false, "Fix it\n\nnow".into(), last).as_deref(), Some("draft"));
        assert_eq!(data, AmendData::default());
        // A changed message stays.
        data.replacement(true, "draft".into(), last);
        assert_eq!(data.replacement(false, "Fix that".into(), last), None);
        // The same but for spaces.
        assert_eq!(data.replacement(true, "Fix  it now".into(), last), None);
        assert_eq!(data.replacement(true, "draft".into(), || Some(" ".into())), None);
    }
}
