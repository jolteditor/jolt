// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: written for Rust in place of `createFile` of
// platform/analysis-api/src/com/intellij/codeInsight/completion/command/CommandCompletionFactory.kt.

//! Questions about an open file as if some of its characters weren't there. IntelliJ asks them of a copy of the file; a
//! server has only the one, so it is told that they are gone, and then that they are back, in the same version.
//!
//! Whatever else is sent meanwhile ends it first, so that nobody else gets answers about that text.

use std::ops::Range;
use std::sync::MutexGuard;

use jolt_util::machine_path::{MachinePath, MachinePathBuf};
use lsp_types::notification::{Cancel, DidChangeTextDocument};
use lsp_types::{
    CancelParams, DidChangeTextDocumentParams, NumberOrString, TextDocumentContentChangeEvent, TextDocumentSyncKind,
    VersionedTextDocumentIdentifier,
};

use crate::client::{Client, Failure, Shared, State};
use crate::documents::OpenDocument;
use crate::uri::uri_of;

/// Versions from this one on are of supposed texts.
const SUPPOSED: i32 = 1 << 30;

/// The text that the server is to see now.
pub(crate) struct Supposed {
    /// Its version tells it from others.
    pub document: OpenDocument,
    path: MachinePathBuf,
    /// The characters left out, and where.
    without: Range<usize>,
    /// The requests about it.
    pub requests: Vec<i64>,
}

/// Lets a server see an open file without some characters, until it is dropped or something else is sent to the server.
pub struct Supposition(Client);

impl Supposition {
    /// The server, for questions about that text only.
    pub fn client(&self) -> &Client {
        &self.0
    }

    /// Whether nothing has ended it, so that its answers are complete.
    pub fn holds(&self) -> bool {
        self.0.shared().supposed.as_ref().is_some_and(|supposed| Some(supposed.document.version) == self.0.1)
    }
}

impl Drop for Supposition {
    fn drop(&mut self) {
        if self.holds() {
            self.0.shared().stop_supposing();
        }
    }
}

impl Client {
    /// Leaves out the characters `without` of an open file for the server. None while it has questions to answer, as it may
    /// be asked about the text as it is, and if it can't follow changes.
    pub fn suppose(&self, path: &MachinePath, without: Range<usize>) -> Option<Supposition> {
        let mut shared = self.shared();
        if shared.state != State::Running
            || shared.supposed.is_some()
            || !shared.pending.is_empty()
            || shared.sync_kind() == TextDocumentSyncKind::NONE
        {
            return None;
        }
        let mut document = shared.documents.get(path)?.clone();
        let change = document.leave_out(without.clone());
        shared.last_supposed += 1;
        document.version = SUPPOSED + shared.last_supposed;
        let version = document.version;
        shared.tell_change(path, change, &document);
        shared.supposed = Some(Supposed { document, path: path.to_owned(), without, requests: Vec::new() });
        drop(shared);
        Some(Supposition(self.within(Some(version))))
    }

    /// Before something is sent: ends what others suppose. Whether it can be sent, which it can't once what this client
    /// supposes has ended.
    pub(crate) fn use_text(&self, shared: &mut MutexGuard<'_, Shared>) -> bool {
        match self.1 {
            Some(version) => shared.supposed.as_ref().is_some_and(|supposed| supposed.document.version == version),
            None => {
                shared.stop_supposing();
                true
            }
        }
    }

    /// The open file as this client is to see it.
    pub(crate) fn document<'a>(&self, shared: &'a Shared, path: &MachinePath) -> Option<&'a OpenDocument> {
        match self.1 {
            Some(version) => {
                let supposed = shared.supposed.as_ref().filter(|supposed| supposed.document.version == version)?;
                if supposed.path == path { Some(&supposed.document) } else { shared.documents.get(path) }
            }
            None => shared.documents.get(path),
        }
    }
}

impl Shared {
    /// Sends a change that led to `document`.
    pub(crate) fn tell_change(&self, path: &MachinePath, change: TextDocumentContentChangeEvent, document: &OpenDocument) {
        let (kind, Some(uri)) = (self.sync_kind(), uri_of(path)) else { return };
        let change = match kind {
            TextDocumentSyncKind::NONE => return,
            TextDocumentSyncKind::FULL => {
                TextDocumentContentChangeEvent { range: None, range_length: None, text: document.text.to_string() }
            }
            _ => change,
        };
        let text_document = VersionedTextDocumentIdentifier::new(uri, document.version);
        self.notify::<DidChangeTextDocument>(DidChangeTextDocumentParams { text_document, content_changes: vec![change] });
    }

    /// Whether published diagnostics are of a supposed text.
    pub(crate) fn is_supposed(&self, path: &MachinePath, version: Option<i32>) -> bool {
        match version {
            Some(version) => version >= SUPPOSED,
            None => self.supposed.as_ref().is_some_and(|supposed| supposed.path == path),
        }
    }

    /// Puts the characters back, and answers what was asked about the text without them.
    pub(crate) fn stop_supposing(&mut self) {
        let Some(Supposed { mut document, path, without, requests }) = self.supposed.take() else { return };
        for id in requests {
            if let Some(callback) = self.pending.remove(&id) {
                self.notify::<Cancel>(CancelParams { id: NumberOrString::Number(id as i32) });
                callback(Err(Failure::NotRunning));
            }
        }
        let Some(real) = self.documents.get(&path) else { return };
        let left_out = real.text.slice(without.clone()).to_string();
        let (change, _) = document.change(without.start..without.start, &left_out);
        self.tell_change(&path, change, real);
    }
}
