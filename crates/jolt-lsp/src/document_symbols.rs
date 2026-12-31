// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/features/documentSymbol/converters.kt
// - platform/lsp/src/api/LspClientCapabilities.kt (`documentSymbol`)

//! What a file declares (`textDocument/documentSymbol`).

use jolt_util::machine_path::MachinePath;
use lsp_types::*;

use crate::client::Client;
use crate::{path_to_uri, to_offset, to_range};

/// Something a file declares, with what is declared in it.
#[derive(Debug, Clone, PartialEq)]
pub struct FileSymbol {
    pub name: String,
    pub detail: Option<String>,
    pub kind: SymbolKind,
    pub deprecated: bool,
    /// All of it, in characters.
    pub range: std::ops::Range<usize>,
    /// Where its name starts.
    pub start: usize,
    pub children: Vec<FileSymbol>,
}

pub(crate) fn capabilities() -> DocumentSymbolClientCapabilities {
    DocumentSymbolClientCapabilities {
        dynamic_registration: Some(false),
        symbol_kind: Some(SymbolKindCapability { value_set: Some(crate::workspace_symbols::KINDS.to_vec()) }),
        hierarchical_document_symbol_support: Some(true),
        tag_support: Some(TagSupport { value_set: vec![SymbolTag::DEPRECATED] }),
    }
}

impl Client {
    /// Whether the server can tell what files declare (`supportsDocumentSymbol`).
    pub fn finds_file_symbols(&self) -> bool {
        !matches!(self.capabilities().document_symbol_provider, None | Some(OneOf::Left(false)))
    }

    /// Asks for what an open file declares; the answer is none if the server didn't give any.
    pub fn file_symbols(&self, path: &MachinePath) -> Option<impl Future<Output = Option<Vec<FileSymbol>>> + Send + use<>> {
        self.symbols_of(path, self.text(path)?)
    }

    /// The same of a file that need not be open, whose text on the disk is `text`.
    pub fn symbols_of(
        &self,
        path: &MachinePath,
        text: ropey::Rope,
    ) -> Option<impl Future<Output = Option<Vec<FileSymbol>>> + Send + use<>> {
        if !self.finds_file_symbols() {
            return None;
        }
        let response = self.request::<request::DocumentSymbolRequest>(DocumentSymbolParams {
            text_document: TextDocumentIdentifier::new(path_to_uri(path).ok()?),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        });
        Some(async move {
            let found = response.await.inspect_err(|error| log::debug!("document symbols: {error}")).ok()?;
            Some(file_symbols(found?, &text))
        })
    }
}

/// `toDocumentSymbols`.
fn file_symbols(response: DocumentSymbolResponse, text: &ropey::Rope) -> Vec<FileSymbol> {
    match response {
        DocumentSymbolResponse::Nested(symbols) => symbols.into_iter().map(|symbol| nested(symbol, text)).collect(),
        DocumentSymbolResponse::Flat(symbols) => tree(symbols, text),
    }
}

fn is_deprecated(tags: &Option<Vec<SymbolTag>>, deprecated: Option<bool>) -> bool {
    tags.as_ref().map_or(deprecated == Some(true), |tags| tags.contains(&SymbolTag::DEPRECATED))
}

#[allow(deprecated)]
fn nested(symbol: DocumentSymbol, text: &ropey::Rope) -> FileSymbol {
    FileSymbol {
        deprecated: is_deprecated(&symbol.tags, symbol.deprecated),
        name: symbol.name,
        detail: symbol.detail,
        kind: symbol.kind,
        range: to_range(text, symbol.range).unwrap_or_default(),
        start: to_offset(text, symbol.selection_range.start).unwrap_or(0),
        children: symbol.children.unwrap_or_default().into_iter().map(|child| nested(child, text)).collect(),
    }
}

/// `toDocumentSymbolTree`: a symbol goes into the last one that is around it.
#[allow(deprecated)]
fn tree(symbols: Vec<SymbolInformation>, text: &ropey::Rope) -> Vec<FileSymbol> {
    let mut symbols: Vec<_> = symbols
        .into_iter()
        .map(|symbol| {
            let range = to_range(text, symbol.location.range).unwrap_or_default();
            FileSymbol {
                deprecated: is_deprecated(&symbol.tags, symbol.deprecated),
                name: symbol.name,
                detail: None,
                kind: symbol.kind,
                start: range.start,
                range,
                children: Vec::new(),
            }
        })
        .collect();
    symbols.sort_by_key(|symbol| (symbol.range.start, std::cmp::Reverse(symbol.range.end)));
    let mut found: Vec<FileSymbol> = Vec::new();
    for symbol in symbols {
        let mut level = &mut found;
        while level.last().is_some_and(|last| symbol.range.end <= last.range.end && symbol.range != last.range) {
            level = &mut level.last_mut().expect("there is one").children;
        }
        level.push(symbol);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn both_kinds_of_answers() {
        let text = ropey::Rope::from_str("class A\n  é f\n  g\nclass B\n");
        let range =
            |a: (u32, u32), b: (u32, u32)| json!({"start": {"line": a.0, "character": a.1}, "end": {"line": b.0, "character": b.1}});
        let flat = |name: &str, range| json!({"name": name, "kind": 5, "location": {"uri": "file:///a", "range": range}});
        let old = json!([
            flat("B", range((3, 0), (3, 7))),
            flat("g", range((2, 2), (2, 3))),
            flat("A", range((0, 0), (2, 3))),
            flat("f", range((1, 2), (1, 5))),
        ]);
        let found = file_symbols(serde_json::from_value(old).unwrap(), &text);
        let names = |symbols: &[FileSymbol]| symbols.iter().map(|symbol| symbol.name.clone()).collect::<Vec<_>>();
        assert_eq!((names(&found), names(&found[0].children)), (vec!["A".into(), "B".into()], vec!["f".into(), "g".into()]));
        let new = json!([{
            "name": "f", "detail": "()", "kind": 12, "tags": [1],
            "range": range((1, 2), (1, 5)), "selectionRange": range((1, 4), (1, 5)),
        }]);
        let found = file_symbols(serde_json::from_value(new).unwrap(), &text);
        assert_eq!(
            (found[0].range.clone(), found[0].start, found[0].deprecated, found[0].detail.as_deref()),
            (10..13, 12, true, Some("()"))
        );
    }
}
