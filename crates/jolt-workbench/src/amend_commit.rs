// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/vcs/commit/AmendCommitHandlerImpl.kt
// - platform/vcs-impl/src/com/intellij/vcs/commit/NonModalAmendCommitHandler.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/ui/CommitMessage.java

//! The commit message while a commit is amended: the last commit's takes the place of the one written, which comes back when
//! amending is switched off, unless the message was changed.

use gpui::{App, Entity, Focusable as _, Window};
use jolt_editor::Editor;
use jolt_git::Repository;

/// `CommitMessage.getComment`.
pub(crate) fn message_text(message: &Entity<Editor>, cx: &App) -> String {
    message.read(cx).text().trim_end().to_owned()
}

/// `EditorTextField.setText`: one step to undo.
pub(crate) fn set_message(message: &Entity<Editor>, text: &str, cx: &mut App) {
    message.update(cx, |editor, cx| editor.replace_text(0, editor.document().len_chars(), text, cx));
}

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

    /// `amendCommitModeToggled`, with `setCommitMessageAndFocus`: all of the message is selected.
    pub fn toggled(&mut self, amend: bool, repository: Option<&Repository>, message: &Entity<Editor>, window: &mut Window, cx: &mut App) {
        let last = || repository.and_then(|repository| repository.last_commit_message().ok());
        let Some(text) = self.replacement(amend, message_text(message, cx), last) else { return };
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
