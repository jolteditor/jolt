// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/vcs/commit/AbstractCommitMessagePolicy.kt
// - platform/vcs-impl/src/com/intellij/vcs/commit/ChangesViewCommitMessagePolicy.kt
// - plugins/git4idea/backend/src/index/GitStageCommitMessagePolicy.kt
// - plugins/git4idea/backend/src/commit/GitMergeCommitMessagePolicy.kt
// - plugins/git4idea/backend/src/commit/GitTemplateCommitMessageProvider.kt

//! What the Commit window's message starts with: the message git has ready for a merge, the commit template, or the one
//! written last.

use jolt_settings::vcs_configuration as stored;
use jolt_util::machine_path::MachinePathBuf;

/// `lastSetMessage`: the last message that the user didn't write.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Message {
    text: String,
    /// Not to be kept once nothing needs it any more, unless the user changed it (`CommitMessage.disposable`).
    disposable: bool,
}

/// `ChangesViewCommitMessagePolicy`, and `GitStageCommitMessagePolicy` with the staging area.
pub(super) struct MessagePolicy {
    root: MachinePathBuf,
    staging: bool,
    last_set: Message,
    /// The change list's comment, which follows the message. The staging area has the last message committed instead.
    comment: String,
    /// `GitMergeCommitMessageHolder.currentMessage`.
    merge: Option<String>,
    template: Option<String>,
    /// Git has said what it has ready.
    is_loaded: bool,
}

impl MessagePolicy {
    /// The policy, and the message it starts with.
    pub fn new(root: MachinePathBuf, staging: bool) -> (Self, String) {
        let comment = stored::change_list_comment(&root);
        let (merge, template) = (None, None);
        let mut policy = Self { root, staging, last_set: Message::default(), comment, merge, template, is_loaded: false };
        let text = policy.start();
        (policy, text)
    }

    /// The staging area was switched on or off, with `current` in the field.
    pub fn set_staging(&mut self, staging: bool, current: &str) -> String {
        self.store(current);
        self.staging = staging;
        self.start()
    }

    fn start(&mut self) -> String {
        let message = self.new_message();
        self.set(message)
    }

    /// `getNewCommitMessage`.
    fn new_message(&self) -> Message {
        match (&self.merge, &self.template) {
            (Some(merge), _) => Message { text: merge.clone(), disposable: true },
            (None, Some(template)) => Message { text: template.clone(), disposable: false },
            (None, None) => self.kept(),
        }
    }

    /// `getCommitMessageFromChangelistDescription`, `getPersistedCommitMessage`.
    fn kept(&self) -> Message {
        let text = match self.staging {
            true => stored::last_commit_message(&self.root).unwrap_or_default(),
            false => Some(self.comment.clone()).filter(|comment| !comment.trim().is_empty()).unwrap_or_default(),
        };
        Message { text, disposable: false }
    }

    fn set(&mut self, message: Message) -> String {
        self.last_set = message;
        self.last_set.text.clone()
    }

    fn is_disposable(&self, current: &str) -> bool {
        self.last_set.disposable && self.last_set.text.trim() == current.trim()
    }

    /// `saveMessageToChangeListDescription`, `saveCommitMessage`.
    fn keep(&mut self, current: &str) {
        if self.is_disposable(current) {
            return;
        }
        if self.staging {
            stored::set_last_commit_message(&self.root, current);
        } else {
            self.comment = current.to_owned();
        }
    }

    /// The message in the field changed, by whatever (`addCommitMessageListener`).
    pub fn changed(&mut self, current: &str) {
        if !self.staging {
            self.comment = current.to_owned();
        }
    }

    /// `onBeforeCommit`.
    pub fn before_commit(&mut self, current: &str) {
        if !self.is_disposable(current) {
            stored::save_commit_message(&self.root, current);
        }
        self.keep(current);
    }

    /// `onAfterCommit`: the message that the field gets.
    pub fn after_commit(&mut self) -> String {
        if !stored::is_on(&self.root, stored::VcsOption::ClearsMessage) {
            return self.start();
        }
        // `cleanupStoredMessage`.
        if self.staging {
            stored::set_last_commit_message(&self.root, "");
        } else {
            self.comment.clear();
        }
        self.set(Message::default())
    }

    /// Git has these ready now; the message that takes the place of `current`, if one does.
    pub fn read(&mut self, merge: Option<String>, template: Option<String>, current: &str) -> Option<String> {
        let is_first = !std::mem::replace(&mut self.is_loaded, true);
        let had_merge = std::mem::replace(&mut self.merge, merge);
        // `GitCommitTemplateMessageUpdater.previousTemplate`: one that goes is remembered.
        let new_template = template.as_ref().filter(|template| self.template.as_ref() != Some(template)).cloned();
        self.template = template;
        if had_merge != self.merge {
            // `DelayedMessageController`.
            if self.merge.is_some() {
                self.keep(current);
                return Some(self.start());
            }
            return self.is_disposable(current).then(|| {
                let kept = self.kept();
                self.set(kept)
            });
        }
        let template = new_template.filter(|_| self.merge.is_none())?;
        // `updateCommitMessage`; the message that a project opens with is the template whatever is set.
        if !is_first && stored::is_on(&self.root, stored::VcsOption::ClearsMessage) {
            return None;
        }
        stored::save_commit_message(&self.root, current);
        Some(self.set(Message { text: template, disposable: false }))
    }

    /// Writes down what is to come back when the project is opened again.
    pub fn store(&mut self, current: &str) {
        self.keep(current);
        stored::set_change_list_comment(&self.root, &self.comment);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some(text: &str) -> Option<String> {
        Some(text.to_owned())
    }

    /// A policy for a project that no other test uses, whose file goes with the test's folder.
    fn policy(name: &str, staging: bool) -> MessagePolicy {
        let root = std::env::temp_dir().join(format!("jolt-message-policy-{name}-{}", std::process::id()));
        jolt_settings::ProjectProperties::keep_in_memory(&MachinePathBuf::from(&root));
        MessagePolicy::new(root.into(), staging).0
    }

    #[test]
    fn a_commit_leaves_its_message() {
        for staging in [false, true] {
            let mut policy = policy("commit", staging);
            policy.changed("Fix it");
            policy.before_commit("Fix it");
            assert_eq!(policy.after_commit(), "Fix it");
            assert_eq!(stored::recent_messages(&policy.root), ["Fix it"]);
            stored::set_on(&policy.root, stored::VcsOption::ClearsMessage, true);
            assert_eq!(policy.after_commit(), "");
            assert_eq!(policy.kept().text, "");
            stored::set_on(&policy.root, stored::VcsOption::ClearsMessage, false);
        }
    }

    #[test]
    fn a_merge_gives_its_message_for_a_while() {
        let mut policy = policy("merge", true);
        assert_eq!(policy.read(None, None, "draft"), None);
        assert_eq!(policy.read(some("Merge x\n"), None, "draft").as_deref(), Some("Merge x\n"));
        assert_eq!(policy.read(some("Merge x\n"), None, "Merge x"), None);
        assert_eq!(policy.read(None, None, "Merge x").as_deref(), Some("draft"));
        // One that was changed stays.
        policy.read(some("Merge y\n"), None, "draft");
        assert_eq!(policy.read(None, None, "Merge y, and more"), None);
        // It isn't one to be offered again.
        policy.read(some("Merge z"), None, "");
        policy.before_commit("Merge z");
        assert!(stored::recent_messages(&policy.root).is_empty());
    }

    #[test]
    fn a_template_replaces_the_message() {
        let mut policy = policy("template", false);
        policy.changed("draft");
        assert_eq!(policy.read(None, some("# Why\n"), "draft").as_deref(), Some("# Why\n"));
        assert_eq!(stored::recent_messages(&policy.root), ["draft"]);
        assert_eq!(policy.read(None, some("# Why\n"), "# Why\nmore"), None);
        policy.before_commit("Done");
        assert_eq!(policy.after_commit(), "# Why\n");
        assert_eq!(policy.read(None, some("# How\n"), "").as_deref(), Some("# How\n"));
        // It leaves with nothing in its place.
        assert_eq!(policy.read(None, None, "# How"), None);
    }
}
