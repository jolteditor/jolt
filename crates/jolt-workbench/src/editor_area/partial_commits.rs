// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/ex/PartialLocalLineStatusTracker.kt (handlePartialCommit)
// - platform/vcs-impl/src/com/intellij/openapi/vcs/impl/PartialChangesUtil.kt
// - plugins/git4idea/backend/src/checkin/GitCheckinEnvironment.kt (addPartialChangesToIndex)

//! What a commit takes of files whose changes are included in part, and what is left of them after it.

use std::collections::HashMap;
use std::sync::Arc;

use futures::future::{BoxFuture, FutureExt as _};
use gpui::{App, Context, Entity};
use jolt_editor::Document;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use super::EditorArea;
use super::line_status::Base;
use super::storage::FileState;
use crate::partial_changes::{FileInclusion, PartialChanges};
use crate::workers;

/// What the contents of files are made from that a commit takes a part of.
#[derive(Default)]
pub(crate) struct PartialTexts(HashMap<MachinePathBuf, PartialText>);

struct PartialText {
    /// `HEAD`'s.
    base: Arc<String>,
    /// For a file that isn't open.
    on_disk: Option<Arc<Document>>,
}

impl EditorArea {
    /// Which of the files' changes the next commit takes.
    pub(crate) fn partial_changes(&self) -> &Entity<PartialChanges> {
        &self.partial_changes
    }

    /// A file's text now, and that text in the file's encoding and with its line separators. `on_disk` is that of a file that isn't open.
    fn encoder(
        &self,
        path: &MachinePath,
        on_disk: Option<&Arc<Document>>,
        cx: &App,
    ) -> Option<(Arc<Document>, impl Fn(&str) -> Vec<u8> + use<>)> {
        let cached = self.cached_editor(path).zip(self.entry(path).and_then(|entry| entry.file.as_ref()));
        let (document, format) = match cached {
            Some((editor, state)) => (editor.read(cx).document().clone(), state.format),
            None => (on_disk?.clone(), FileState::new(on_disk?.clone()).format),
        };
        Some((document, move |text: &str| format.encode(&Document::from_text(text))))
    }

    /// The text of an open file as the file would hold it.
    pub(crate) fn encoded(&self, path: &MachinePath, text: &str, cx: &App) -> Vec<u8> {
        self.encoder(path, None, cx).map_or_else(|| text.as_bytes().to_vec(), |(_, encode)| encode(text))
    }

    /// Reads what [`Self::partial_content`] needs of those of the files that the next commit takes a part of.
    pub(crate) fn read_partial(&self, paths: Vec<MachinePathBuf>, cx: &mut Context<Self>) -> BoxFuture<'static, PartialTexts> {
        let is_partial = |path: &MachinePathBuf| self.partial_changes.read(cx).is_partly_included(path);
        let partial: Vec<_> = paths.into_iter().filter(is_partial).collect();
        let mut reading = Vec::new();
        for path in partial {
            let repository = crate::git::Repository::discover(&path, cx);
            let text = self.cached_editor(&path).is_none().then(|| super::disk::texts(&self.root, vec![path.clone()], cx));
            reading.push(async move {
                let Base::Text(base) = Base::of(repository.as_ref(), &path).await else { return None };
                let on_disk = match text {
                    Some(text) => text.await.remove(&path),
                    None => None,
                };
                Some((path, PartialText { base, on_disk }))
            });
        }
        async move { PartialTexts(futures::future::join_all(reading).await.into_iter().flatten().collect()) }.boxed()
    }

    /// What the commit makes of a file that it takes a part of, as its text and as it is stored. None if it takes all of it.
    pub(crate) fn partial_content(
        &mut self,
        path: &MachinePath,
        texts: &PartialTexts,
        cx: &mut Context<Self>,
    ) -> Option<(Arc<String>, Vec<u8>)> {
        if !self.partial_changes.read(cx).is_partly_included(path) {
            return None;
        }
        // Both texts may have changed since they were compared.
        let PartialText { base, on_disk } = texts.0.get(path)?;
        let (document, encode) = self.encoder(path, on_disk.as_ref(), cx)?;
        self.partial_changes.update(cx, |changes, cx| changes.compared(path, base, document.rope().clone(), cx));
        let changes = self.partial_changes.read(cx);
        let tracker = changes.tracker(path).filter(|tracker| tracker.inclusion() != FileInclusion::All)?;
        let content = tracker.content();
        let bytes = encode(&content);
        Some((Arc::new(content), bytes))
    }

    /// The files were committed with these texts, which their changes are now to (`PartialCommitHelper.applyChanges`).
    pub(crate) fn committed(&mut self, contents: Vec<(MachinePathBuf, Arc<String>)>, cx: &mut Context<Self>) {
        for (path, content) in contents {
            self.set_line_status_base(&path, content.clone(), cx);
            if self.partial_changes.read(cx).tracker(&path).is_none() {
                continue;
            }
            if let Some(editor) = self.cached_editor(&path) {
                let text = editor.read(cx).document().rope().clone();
                self.partial_changes.update(cx, |changes, cx| changes.compared(&path, &content, text, cx));
                continue;
            }
            let text = super::disk::texts(&self.root, vec![path.clone()], cx);
            workers::detach(workers::then(text, self, cx, move |this, mut text, cx| {
                if let Some(text) = text.remove(&path) {
                    this.partial_changes.update(cx, |changes, cx| changes.compared(&path, &content, text.rope().clone(), cx));
                }
            }));
        }
    }

    /// The text of a file that the commit takes all of, for [`committed`](Self::committed).
    pub(crate) fn whole_content(&self, path: &MachinePath, cx: &App) -> Option<Arc<String>> {
        self.partial_changes.read(cx).tracker(path)?;
        Some(Arc::new(self.cached_editor(path)?.read(cx).text()))
    }
}
