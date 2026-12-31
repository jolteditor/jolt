// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/features/formatter/LspFormattingService.kt
// - platform/lsp-impl/src/impl/features/formatter/LspOnTypeFormatting.kt
// - platform/lsp-impl/src/impl/features/rename/LspRenameHandler.kt

//! Reformatting a file (`textDocument/formatting`), also around what is typed
//! (`textDocument/onTypeFormatting`), and renaming what is at a place
//! (`textDocument/prepareRename` and `textDocument/rename`).

use std::ops::Range;

use jolt_util::machine_path::MachinePath;
use lsp_types::*;
use serde_json::Value;

use crate::client::{Client, Failure};
use crate::navigation::word_range;
use crate::workspace_edit::{FileChange, FileEdit, edited, file_changes, placed_edits};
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

fn file_edits(edits: Option<Vec<TextEdit>>) -> Vec<FileEdit> {
    let edit = |edit: TextEdit| FileEdit { range: edit.range, new_text: edit.new_text, is_snippet: false };
    edits.unwrap_or_default().into_iter().map(edit).collect()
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
        path: &MachinePath,
        range: Option<Range<usize>>,
        (indent, tabs): (usize, bool),
    ) -> Option<impl Future<Output = Result<Vec<FileEdit>, Failure>> + Send + use<>> {
        if !(if range.is_some() { self.formats_ranges() } else { self.formats() }) {
            return None;
        }
        let text = self.text(path)?;
        let text_document = TextDocumentIdentifier::new(path_to_uri(path).ok()?);
        // Without this, the servers for JSON, HTML and CSS take the last line break away.
        let insert_final_newline = (text.len_lines() > 1 && text.line(text.len_lines() - 1).len_bytes() == 0).then_some(true);
        let options =
            FormattingOptions { tab_size: indent as u32, insert_spaces: !tabs, insert_final_newline, ..FormattingOptions::default() };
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
            Ok(file_edits(edits))
        })
    }

    /// The text of an open file once that is done; none if it stays as it is.
    pub fn formatted_text(
        &self,
        path: &MachinePath,
        range: Option<Range<usize>>,
        indents: (usize, bool),
    ) -> Option<impl Future<Output = Option<String>> + Send + use<>> {
        let (text, asked) = (self.text(path)?, self.format(path, range, indents)?);
        Some(async move {
            let edits = placed_edits(&text, &asked.await.ok()?).filter(|edits| !edits.is_empty())?;
            Some(edited(&text, &edits.into_iter().map(|(range, edit)| (range, edit.new_text)).collect::<Vec<_>>()))
        })
    }

    /// Whether the server has something to put right after `character` is typed (`isClientApplicable`), and is asked to.
    pub fn formats_after(&self, character: char) -> bool {
        let triggers = self.capabilities().document_on_type_formatting_provider.filter(|_| self.config().formats_on_typing);
        triggers.is_some_and(|triggers| {
            let more = triggers.more_trigger_character.unwrap_or_default();
            std::iter::once(triggers.first_trigger_character).chain(more).any(|trigger| trigger.chars().eq([character]))
        })
    }

    /// Asks what to change after `character` was typed before `offset` of an open file, with indents as in [`Self::format`].
    pub fn format_after(
        &self,
        path: &MachinePath,
        offset: usize,
        character: char,
        (indent, tabs): (usize, bool),
    ) -> Option<impl Future<Output = Result<Vec<FileEdit>, Failure>> + Send + use<>> {
        let text = self.text(path)?;
        let asked = self.request::<request::OnTypeFormatting>(DocumentOnTypeFormattingParams {
            text_document_position: self.place(path, &text, offset)?,
            ch: character.to_string(),
            options: FormattingOptions { tab_size: indent as u32, insert_spaces: !tabs, ..FormattingOptions::default() },
        });
        Some(async move { Ok(file_edits(asked.await?)) })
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
        path: &MachinePath,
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
        path: &MachinePath,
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
        let machine = self.machine();
        Some(async move { asked.await?.map_or(Ok(Vec::new()), |edit| file_changes(edit, &machine).map_err(Failure::Invalid)) })
    }
}
