// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lsp-impl/src/impl/features/folding/LspFoldingRangeCache.kt.

//! The parts of a file that can be folded (`textDocument/foldingRange`).

use std::ops::Range;

use jolt_util::machine_path::MachinePath;
use lsp_types::*;

use crate::client::Client;
use crate::{path_to_uri, to_offset};

/// What is folded, where the server says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoldingKind {
    Comment,
    Imports,
    Region,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FoldingRange {
    pub range: Range<usize>,
    pub kind: Option<FoldingKind>,
    /// What shows in its place.
    pub collapsed_text: Option<String>,
}

pub(crate) fn capabilities() -> FoldingRangeClientCapabilities {
    FoldingRangeClientCapabilities {
        dynamic_registration: Some(false),
        range_limit: None,
        line_folding_only: Some(false),
        folding_range_kind: Some(FoldingRangeKindCapability {
            value_set: Some(vec![FoldingRangeKind::Comment, FoldingRangeKind::Imports, FoldingRangeKind::Region]),
        }),
        folding_range: Some(FoldingRangeCapability { collapsed_text: Some(true) }),
    }
}

impl FoldingRange {
    /// A place without a character is its line's end (`foldingRangeToLsp4jRange`).
    fn new(found: lsp_types::FoldingRange, text: &ropey::Rope) -> Option<Self> {
        let offset = |line, character: Option<u32>| to_offset(text, Position::new(line, character.unwrap_or(u32::MAX)));
        let range = offset(found.start_line, found.start_character)?..offset(found.end_line, found.end_character)?;
        let kind = found.kind.map(|kind| match kind {
            FoldingRangeKind::Comment => FoldingKind::Comment,
            FoldingRangeKind::Imports => FoldingKind::Imports,
            FoldingRangeKind::Region => FoldingKind::Region,
        });
        (range.start < range.end).then_some(Self { range, kind, collapsed_text: found.collapsed_text })
    }
}

impl Client {
    /// Asks what can be folded in an open file; the answer has none if the server can't say now.
    pub fn folding_ranges(&self, path: &MachinePath) -> Option<impl Future<Output = Option<Vec<FoldingRange>>> + Send + use<>> {
        match self.capabilities().folding_range_provider? {
            FoldingRangeProviderCapability::Simple(false) => return None,
            FoldingRangeProviderCapability::Simple(true)
            | FoldingRangeProviderCapability::FoldingProvider(_)
            | FoldingRangeProviderCapability::Options(_) => {}
        }
        let text = self.text(path)?;
        let response = self.request::<request::FoldingRangeRequest>(FoldingRangeParams {
            text_document: TextDocumentIdentifier::new(path_to_uri(path).ok()?),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        });
        Some(async move {
            let found = response.await.inspect_err(|error| log::debug!("folding ranges: {error}")).ok()?;
            Some(found.unwrap_or_default().into_iter().filter_map(|found| FoldingRange::new(found, &text)).collect())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_place_without_a_character_is_the_lines_end() {
        let text = ropey::Rope::from_str("fn f() {\n    1\n}\n");
        let found = |value| FoldingRange::new(serde_json::from_value(value).unwrap(), &text);
        let whole = found(json!({"startLine": 0, "endLine": 1})).unwrap();
        assert_eq!(whole, FoldingRange { range: 8..14, kind: None, collapsed_text: None });
        let exact = json!({"startLine": 0, "startCharacter": 7, "endLine": 2, "endCharacter": 1, "kind": "region", "collapsedText": "{}"});
        let exact = found(exact).unwrap();
        assert_eq!(exact, FoldingRange { range: 7..16, kind: Some(FoldingKind::Region), collapsed_text: Some("{}".into()) });
        assert_eq!(found(json!({"startLine": 1, "endLine": 1})), None);
    }
}
