// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/features/parameterInfo/LspParameterInfoHandler.kt
// - platform/lsp-impl/src/impl/features/parameterInfo/LspParameterInfoTypedHandler.kt

//! What a call takes (`textDocument/signatureHelp`), and which of it the caret is at.

use std::ops::Range;

use jolt_util::machine_path::MachinePath;
use lsp_types::*;

use crate::client::Client;
use crate::path_to_uri;

/// The ways to call something.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Signatures {
    pub all: Vec<Signature>,
    /// The one the call matches.
    pub active: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Signature {
    pub label: String,
    /// The current parameter's place in the label, in bytes.
    pub current: Option<Range<usize>>,
    /// Where all its parameters are in the label, if the server says so.
    parameters: Option<Range<usize>>,
}

/// `CodeInsightBundle`'s `parameter.info.no.parameters`.
const NO_PARAMETERS: &str = "<no parameters>";

impl Signature {
    /// The signature without what surrounds its parameters (`MethodParameterInfoHandler.getUIPresentation`).
    pub fn parameters_only(self) -> Self {
        let Some(Range { start, end }) = self.parameters else { return self };
        let label = if start == end { NO_PARAMETERS.to_owned() } else { self.label[start..end].to_owned() };
        let current = self.current.map(|current| current.start - start..current.end - start);
        Self { parameters: Some(0..label.len()), label, current }
    }
}

pub(crate) fn capabilities() -> SignatureHelpClientCapabilities {
    SignatureHelpClientCapabilities {
        dynamic_registration: Some(false),
        signature_information: Some(SignatureInformationSettings {
            documentation_format: Some(vec![MarkupKind::Markdown, MarkupKind::PlainText]),
            parameter_information: Some(ParameterInformationSettings { label_offset_support: Some(true) }),
            active_parameter_support: Some(true),
        }),
        context_support: Some(false),
    }
}

impl Client {
    /// Whether it tells what calls take.
    pub fn has_signature_help(&self) -> bool {
        self.capabilities().signature_help_provider.is_some()
    }

    /// Whether typing `character` asks what a call takes (`getSignatureHelpTriggerCharacters`).
    pub fn signature_help_after(&self, character: char) -> bool {
        self.capabilities()
            .signature_help_provider
            .and_then(|options| options.trigger_characters)
            .is_some_and(|characters| characters.iter().any(|trigger| trigger.chars().eq([character])))
    }

    /// Asks what the call at `offset` of an open file takes.
    pub fn signatures(&self, path: &MachinePath, offset: usize) -> Option<impl Future<Output = Option<Signatures>> + Send + use<>> {
        self.capabilities().signature_help_provider?;
        let text = self.text(path)?;
        let place = TextDocumentPositionParams::new(
            TextDocumentIdentifier::new(path_to_uri(path).ok()?),
            crate::to_position(&text, offset.min(text.len_chars())),
        );
        let response = self.request::<request::SignatureHelpRequest>(SignatureHelpParams {
            context: None,
            text_document_position_params: place,
            work_done_progress_params: WorkDoneProgressParams::default(),
        });
        Some(async move {
            let found = response.await.inspect_err(|error| log::debug!("signature help: {error}")).ok().flatten();
            found.and_then(signatures)
        })
    }
}

fn signatures(help: SignatureHelp) -> Option<Signatures> {
    // `getActiveSignature`: the first, if the server names none that is there.
    let active = help.active_signature.map(|active| active as usize).filter(|active| *active < help.signatures.len()).unwrap_or(0);
    let all: Vec<Signature> = help
        .signatures
        .into_iter()
        .map(|signature| {
            let parameters = signature.parameters.unwrap_or_default();
            let current = current_parameter(parameters.len(), signature.active_parameter, help.active_parameter);
            let ranges = parameter_ranges(&signature.label, &parameters);
            let all: Option<Vec<_>> = ranges.iter().cloned().collect();
            // All of them in their order, or there are none.
            let all = all.filter(|all| all.is_sorted_by(|a, b| a.end <= b.start));
            let parameters = all.map(|all| all.first().map_or(0, |first| first.start)..all.last().map_or(0, |last| last.end));
            Signature { label: signature.label, current: current.and_then(|current| ranges[current].clone()), parameters }
        })
        .collect();
    (!all.is_empty()).then_some(Signatures { all, active })
}

/// `getActiveParameterIndex`: a signature's own word counts first; an index past the end means none there, and the first in
/// the whole answer's.
fn current_parameter(count: usize, own: Option<u32>, common: Option<u32>) -> Option<usize> {
    if count == 0 {
        return None;
    }
    match own {
        Some(own) => Some(own as usize).filter(|own| *own < count),
        None => common.map(|common| if (common as usize) < count { common as usize } else { 0 }),
    }
}

/// Where each parameter is in the label.
fn parameter_ranges(label: &str, parameters: &[ParameterInformation]) -> Vec<Option<Range<usize>>> {
    let mut search_from = 0;
    let find = |parameter: &ParameterInformation| {
        let range = match &parameter.label {
            // Searching after the previous parameter helps when the same text is found earlier in the label.
            ParameterLabel::Simple(text) if text.is_empty() => None,
            ParameterLabel::Simple(text) => {
                let start = label[search_from..].find(text).map(|start| start + search_from).or_else(|| label.find(text))?;
                Some(start..start + text.len())
            }
            ParameterLabel::LabelOffsets([start, end]) if start <= end => Some(byte_offset(label, *start)?..byte_offset(label, *end)?),
            ParameterLabel::LabelOffsets(_) => None,
        };
        if let Some(range) = &range {
            search_from = range.end;
        }
        range
    };
    parameters.iter().map(find).collect()
}

/// The byte at an offset in UTF-16 code units.
fn byte_offset(text: &str, offset: u32) -> Option<usize> {
    let mut units = 0;
    for (index, character) in text.char_indices() {
        if units >= offset {
            return Some(index);
        }
        units += character.len_utf16() as u32;
    }
    (units >= offset).then_some(text.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn current(help: serde_json::Value) -> Vec<Option<String>> {
        let found = signatures(serde_json::from_value(help).unwrap()).unwrap();
        found.all.into_iter().map(|signature| signature.current.map(|current| signature.label[current].to_owned())).collect()
    }

    #[test]
    fn the_current_parameter_is_found_in_the_label() {
        let label = "fn 𝕏(a: a, b: &a)";
        let offsets = json!([{"label": [6, 10]}, {"label": [12, 17]}]);
        let help = |parameters: &serde_json::Value, own, common| json!({"signatures": [{"label": label, "parameters": parameters, "activeParameter": own}], "activeParameter": common});
        assert_eq!(current(help(&offsets, None, Some(1))), [Some("b: &a".to_owned())]);
        assert_eq!(current(help(&offsets, Some(0), Some(1))), [Some("a: a".to_owned())]);
        // Past the end: none, or the first.
        assert_eq!(current(help(&offsets, Some(9), Some(1))), [None]);
        assert_eq!(current(help(&offsets, None, Some(9))), [Some("a: a".to_owned())]);
        assert_eq!(current(help(&offsets, None, None)), [None]);
        let texts = json!([{"label": "a: a"}, {"label": "a"}]);
        let found = signatures(serde_json::from_value(help(&texts, None, Some(1))).unwrap()).unwrap();
        assert_eq!(found.all[0].current, Some(label.len() - 2..label.len() - 1));
    }

    #[test]
    fn the_first_signature_is_active_unless_told() {
        let of = |active| {
            signatures(serde_json::from_value(json!({"signatures": [{"label": "a"}, {"label": "b"}], "activeSignature": active})).unwrap())
        };
        assert_eq!(of(json!(1)).unwrap().active, 1);
        assert_eq!(of(json!(7)).unwrap().active, 0);
        assert_eq!(of(json!(null)).unwrap().active, 0);
        assert!(signatures(serde_json::from_value(json!({"signatures": []})).unwrap()).is_none());
    }
}
