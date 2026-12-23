// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/features/formatter/LspFormattingService.kt
// - platform/lsp-impl/src/impl/features/rename/LspRenameHandler.kt

//! Reformatting a file (`textDocument/formatting`) and renaming what is at a place
//! (`textDocument/prepareRename` and `textDocument/rename`).

use std::ops::Range;
use std::path::Path;

use lsp_types::*;
use serde_json::Value;

use crate::client::{Client, Failure};
use crate::navigation::word_range;
use crate::workspace_edit::{FileChange, FileEdit, file_changes};
use crate::{path_to_uri, to_position, to_range};

/// `textDocument/rename`, answered with the edit as it is.
enum Rename {}

impl request::Request for Rename {
    type Params = RenameParams;
    type Result = Option<Value>;
    const METHOD: &'static str = request::Rename::METHOD;
}

fn is_offered<T>(provider: &Option<OneOf<bool, T>>) -> bool {
    !matches!(provider, None | Some(OneOf::Left(false)))
}

/// What a server says an answer failed for, in words for the user (`ResponseError.message`).
pub fn message(failure: Failure) -> String {
    match failure {
        Failure::Server { message, .. } => message,
        failure => failure.to_string(),
    }
}

impl Client {
    /// Whether the server reformats whole files.
    pub fn formats(&self) -> bool {
        is_offered(&self.capabilities().document_formatting_provider)
    }

    /// Whether the server reformats a part of a file.
    pub fn formats_ranges(&self) -> bool {
        is_offered(&self.capabilities().document_range_formatting_provider)
    }

    /// Asks how to reformat an open file, or `range` of it, with indents of `indent` columns made
    /// of tabs or spaces.
    pub fn format(
        &self,
        path: &Path,
        range: Option<Range<usize>>,
        (indent, tabs): (usize, bool),
    ) -> Option<impl Future<Output = Result<Vec<FileEdit>, Failure>> + Send + use<>> {
        if !(if range.is_some() { self.formats_ranges() } else { self.formats() }) {
            return None;
        }
        let text = self.text(path)?;
        let text_document = TextDocumentIdentifier::new(path_to_uri(path).ok()?);
        let options = FormattingOptions { tab_size: indent as u32, insert_spaces: !tabs, ..FormattingOptions::default() };
        let work_done_progress_params = WorkDoneProgressParams::default();
        let (whole, part) = match range {
            None => {
                let params = DocumentFormattingParams { text_document, options, work_done_progress_params };
                (Some(self.request::<request::Formatting>(params)), None)
            }
            Some(range) => {
                let range = lsp_types::Range::new(to_position(&text, range.start), to_position(&text, range.end));
                let params = DocumentRangeFormattingParams { text_document, range, options, work_done_progress_params };
                (None, Some(self.request::<request::RangeFormatting>(params)))
            }
        };
        Some(async move {
            let edits = match (whole, part) {
                (Some(asked), _) => asked.await?,
                (_, Some(asked)) => asked.await?,
                _ => None,
            };
            let edit = |edit: TextEdit| FileEdit { range: edit.range, new_text: edit.new_text, is_snippet: false };
            Ok(edits.unwrap_or_default().into_iter().map(edit).collect())
        })
    }

    /// Whether the server renames things.
    pub fn renames(&self) -> bool {
        is_offered(&self.capabilities().rename_provider)
    }

    /// Asks which text to type a new name over for the thing at `offset` of an open file, and what
    /// its name is now if that isn't the text. None if nothing there can be renamed.
    #[allow(clippy::type_complexity)]
    pub fn prepare_rename(
        &self,
        path: &Path,
        offset: usize,
    ) -> Option<impl Future<Output = Result<Option<(Range<usize>, Option<String>)>, Failure>> + Send + use<>> {
        let provider = self.capabilities().rename_provider.filter(|provider| *provider != OneOf::Left(false))?;
        let prepares = matches!(provider, OneOf::Right(RenameOptions { prepare_provider: Some(true), .. }));
        let text = self.text(path)?;
        let place = self.place(path, &text, offset)?;
        let asked = prepares.then(|| self.request::<request::PrepareRenameRequest>(place));
        Some(async move {
            // `getRenameableRangeAtOffset`.
            let word = |text| word_range(text, offset).map(|range| (range, None));
            let Some(asked) = asked else { return Ok(word(&text)) };
            Ok(asked.await?.and_then(|found| match found {
                PrepareRenameResponse::Range(range) => Some((to_range(&text, range)?, None)),
                PrepareRenameResponse::RangeWithPlaceholder { range, placeholder } => Some((to_range(&text, range)?, Some(placeholder))),
                PrepareRenameResponse::DefaultBehavior { .. } => word(&text),
            }))
        })
    }

    /// Asks for the changes that give the thing at `offset` of an open file another name.
    pub fn rename(
        &self,
        path: &Path,
        offset: usize,
        new_name: String,
    ) -> Option<impl Future<Output = Result<Vec<FileChange>, Failure>> + Send + use<>> {
        if !self.renames() {
            return None;
        }
        let asked = self.request::<Rename>(RenameParams {
            text_document_position: self.place(path, &self.text(path)?, offset)?,
            new_name,
            work_done_progress_params: WorkDoneProgressParams::default(),
        });
        Some(async move { asked.await?.map_or(Ok(Vec::new()), |edit| file_changes(edit).map_err(Failure::Invalid)) })
    }
}
