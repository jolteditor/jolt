// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/features/highlighting/LspSemanticTokensCache.kt
// - platform/lsp/src/api/customization/LspSemanticTokensCustomizer.kt

//! What the names in a file are (`textDocument/semanticTokens/full`).

use std::ops::Range;

use jolt_util::machine_path::MachinePath;
use lsp_types::*;
use ropey::Rope;

use crate::client::Client;
use crate::{path_to_uri, to_offset};

/// `tokenTypes` and `tokenModifiers` of `LspSemanticTokensSupport`, and that the syntax is colored without them.
pub(crate) fn capabilities() -> SemanticTokensClientCapabilities {
    SemanticTokensClientCapabilities {
        dynamic_registration: Some(false),
        requests: SemanticTokensClientCapabilitiesRequests { range: None, full: Some(SemanticTokensFullOptions::Bool(true)) },
        token_types: vec![
            SemanticTokenType::NAMESPACE,
            SemanticTokenType::TYPE,
            SemanticTokenType::CLASS,
            SemanticTokenType::ENUM,
            SemanticTokenType::INTERFACE,
            SemanticTokenType::STRUCT,
            SemanticTokenType::TYPE_PARAMETER,
            SemanticTokenType::PARAMETER,
            SemanticTokenType::VARIABLE,
            SemanticTokenType::PROPERTY,
            SemanticTokenType::ENUM_MEMBER,
            SemanticTokenType::EVENT,
            SemanticTokenType::FUNCTION,
            SemanticTokenType::METHOD,
            SemanticTokenType::MACRO,
            SemanticTokenType::KEYWORD,
            SemanticTokenType::MODIFIER,
            SemanticTokenType::COMMENT,
            SemanticTokenType::STRING,
            SemanticTokenType::NUMBER,
            SemanticTokenType::REGEXP,
            SemanticTokenType::OPERATOR,
            SemanticTokenType::DECORATOR,
        ],
        token_modifiers: vec![
            SemanticTokenModifier::DECLARATION,
            SemanticTokenModifier::DEFINITION,
            SemanticTokenModifier::READONLY,
            SemanticTokenModifier::STATIC,
            SemanticTokenModifier::DEPRECATED,
            SemanticTokenModifier::ABSTRACT,
            SemanticTokenModifier::ASYNC,
            SemanticTokenModifier::MODIFICATION,
            SemanticTokenModifier::DOCUMENTATION,
            SemanticTokenModifier::DEFAULT_LIBRARY,
            // TypeScript's, which it leaves out for those who don't know it.
            SemanticTokenModifier::new("local"),
        ],
        formats: vec![TokenFormat::RELATIVE],
        overlapping_token_support: Some(false),
        multiline_token_support: Some(false),
        server_cancel_support: Some(false),
        augments_syntax_tokens: Some(true),
    }
}

impl Client {
    fn token_legend(&self) -> Option<SemanticTokensLegend> {
        let options = match self.capabilities().semantic_tokens_provider? {
            SemanticTokensServerCapabilities::SemanticTokensOptions(options) => options,
            SemanticTokensServerCapabilities::SemanticTokensRegistrationOptions(options) => options.semantic_tokens_options,
        };
        options.full.filter(|full| *full != SemanticTokensFullOptions::Bool(false)).map(|_| options.legend)
    }

    /// Asks what the names in an open file are; `kind` chooses among a token's type and its
    /// modifiers' names. The answer has no result if the server can't say now.
    #[allow(clippy::type_complexity)]
    pub fn semantic_tokens<K: Send + 'static, F: Fn(&str, &[&str]) -> Option<K> + Send + 'static>(
        &self,
        path: &MachinePath,
        kind: F,
    ) -> Option<impl Future<Output = Option<Vec<(Range<usize>, K)>>> + Send + use<K, F>> {
        let (legend, text) = (self.token_legend()?, self.text(path)?);
        let response = self.request::<request::SemanticTokensFullRequest>(SemanticTokensParams {
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
            text_document: TextDocumentIdentifier::new(path_to_uri(path).ok()?),
        });
        Some(async move {
            let data = match response.await.inspect_err(|error| log::debug!("semantic tokens: {error}")).ok()?? {
                SemanticTokensResult::Tokens(tokens) => tokens.data,
                SemanticTokensResult::Partial(tokens) => tokens.data,
            };
            Some(decoded(&text, &data, &legend, kind))
        })
    }
}

/// `decodeSemanticTokens`, in the text's order.
fn decoded<K>(
    text: &Rope,
    data: &[SemanticToken],
    legend: &SemanticTokensLegend,
    kind: impl Fn(&str, &[&str]) -> Option<K>,
) -> Vec<(Range<usize>, K)> {
    let mut place = Position::default();
    let mut found: Vec<(Range<usize>, K)> = Vec::new();
    for token in data {
        place.line += token.delta_line;
        place.character = if token.delta_line == 0 { place.character + token.delta_start } else { token.delta_start };
        let Some(name) = legend.token_types.get(token.token_type as usize) else { continue };
        let modifiers = legend
            .token_modifiers
            .iter()
            .enumerate()
            .filter(|(index, _)| token.token_modifiers_bitset.checked_shr(*index as u32).is_some_and(|bits| bits & 1 == 1));
        let modifiers: Vec<_> = modifiers.map(|(_, modifier)| modifier.as_str()).collect();
        let Some(kind) = kind(name.as_str(), &modifiers) else { continue };
        let end = Position::new(place.line, place.character + token.length);
        let (Some(start), Some(end)) = (to_offset(text, place), to_offset(text, end)) else { continue };
        if start < end && found.last().is_none_or(|(last, _)| last.end <= start) {
            found.push((start..end, kind));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_placed_from_the_one_before() {
        let token = |delta_line, delta_start, length, token_type, token_modifiers_bitset| SemanticToken {
            delta_line,
            delta_start,
            length,
            token_type,
            token_modifiers_bitset,
        };
        let legend = SemanticTokensLegend {
            token_types: vec![SemanticTokenType::VARIABLE, SemanticTokenType::KEYWORD],
            token_modifiers: vec![SemanticTokenModifier::DECLARATION, SemanticTokenModifier::STATIC],
        };
        let text = Rope::from_str("let a\n𝄞𝄞 bc d");
        let data = [token(0, 0, 3, 1, 0), token(0, 4, 1, 0, 3), token(1, 5, 2, 0, 2), token(0, 3, 1, 0, 0), token(0, 1, 1, 9, 0)];
        let kind = |name: &str, modifiers: &[&str]| (name == "variable").then(|| modifiers.join(" "));
        let found = decoded(&text, &data, &legend, kind);
        assert_eq!(found, [(4..5, "declaration static".into()), (9..11, "static".into()), (12..13, String::new())]);
    }
}
