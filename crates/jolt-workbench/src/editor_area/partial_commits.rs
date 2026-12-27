// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/ex/PartialLocalLineStatusTracker.kt (handlePartialCommit)
// - platform/vcs-impl/src/com/intellij/openapi/vcs/impl/PartialChangesUtil.kt
// - plugins/git4idea/backend/src/checkin/GitCheckinEnvironment.kt (addPartialChangesToIndex)

//! What a commit takes of files whose changes are included in part, and what is left of them after it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{App, Context, Entity};
use jolt_editor::Document;

use super::EditorArea;
use super::storage::FileState;
use crate::partial_changes::{FileInclusion, PartialChanges};

impl EditorArea {
    /// Which of the files' changes the next commit takes.
    pub(crate) fn partial_changes(&self) -> &Entity<PartialChanges> {
        &self.partial_changes
    }

    /// A file's text now, and that text in the file's encoding and with its line separators.
    fn encoder(&self, path: &Path, cx: &App) -> Option<(Arc<Document>, impl Fn(&str) -> Vec<u8> + use<>)> {
        let cached = self.cached_editor(path).zip(self.entry(path).and_then(|entry| entry.file.as_ref()));
        let (document, format) = match cached {
            Some((editor, state)) => (editor.read(cx).document().clone(), state.format),
            None => match jolt_editor::document::open(path) {
                jolt_editor::document::Opened::Text(document) => (document.clone(), FileState::new(document).format),
                _ => return None,
            },
        };
        Some((document, move |text: &str| format.encode(&Document::from_text(text))))
    }

    /// A text as the file would hold it.
    pub(crate) fn encoded(&self, path: &Path, text: &str, cx: &App) -> Vec<u8> {
        self.encoder(path, cx).map_or_else(|| text.as_bytes().to_vec(), |(_, encode)| encode(text))
    }

    /// What the commit makes of a file that it takes a part of, as its text and as it is stored. None if it takes all of it.
    pub(crate) fn partial_content(&mut self, path: &Path, cx: &mut Context<Self>) -> Option<(Arc<String>, Vec<u8>)> {
        let is_partial = |this: &Self, cx: &App| this.partial_changes.read(cx).is_partly_included(path);
        if !is_partial(self, cx) {
            return None;
        }
        // Both texts may have changed since they were compared.
        let base = super::line_status::load_base(path)?;
        let (document, encode) = self.encoder(path, cx)?;
        self.partial_changes.update(cx, |changes, cx| changes.compared(path, &base, document.rope().clone(), cx));
        let changes = self.partial_changes.read(cx);
        let tracker = changes.tracker(path).filter(|tracker| tracker.inclusion() != FileInclusion::All)?;
        let content = tracker.content();
        let bytes = encode(&content);
        Some((Arc::new(content), bytes))
    }

    /// The files were committed with these texts, which their changes are now to (`PartialCommitHelper.applyChanges`).
    pub(crate) fn committed(&mut self, contents: Vec<(PathBuf, Arc<String>)>, cx: &mut Context<Self>) {
        for (path, content) in contents {
            let text = self.encoder(&path, cx).map(|(document, _)| document.rope().clone());
            if let Some(text) = text.filter(|_| self.partial_changes.read(cx).tracker(&path).is_some()) {
                self.partial_changes.update(cx, |changes, cx| changes.compared(&path, &content, text, cx));
            }
            self.set_line_status_base(&path, content, cx);
        }
    }

    /// The text of a file that the commit takes all of, for [`committed`](Self::committed).
    pub(crate) fn whole_content(&self, path: &Path, cx: &App) -> Option<Arc<String>> {
        self.partial_changes.read(cx).tracker(path)?;
        Some(Arc::new(self.cached_editor(path)?.read(cx).text()))
    }
}
