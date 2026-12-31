// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/features/inlayHint/LspInlayHintsCache.kt
// - platform/lsp-impl/src/impl/features/inlayHint/LspInlayHintRendering.kt

//! What a server shows between a file's characters, such as types that aren't written
//! (`textDocument/inlayHint`).

use futures::FutureExt as _;
use jolt_util::machine_path::{Machine, MachinePath};
use lsp_types::*;

use crate::client::Client;
use crate::navigation::Target;
use crate::{Documentation, DocumentationLayout, path_to_uri, to_offset, to_position, uri_to_path};

/// A hint before the character at `offset`.
#[derive(Debug, Clone)]
pub struct InlayHint {
    pub offset: usize,
    /// Its text, in the parts that may each lead somewhere.
    pub parts: Vec<String>,
    /// Whether there is space before and after it.
    pub padding: (bool, bool),
    hint: lsp_types::InlayHint,
    /// Where the places are that it leads to.
    machine: Machine,
}

pub(crate) fn capabilities() -> InlayHintClientCapabilities {
    InlayHintClientCapabilities {
        dynamic_registration: Some(false),
        resolve_support: Some(InlayHintResolveClientCapabilities {
            properties: ["tooltip", "label.tooltip", "label.location"].map(str::to_owned).to_vec(),
        }),
    }
}

impl InlayHint {
    fn new(hint: lsp_types::InlayHint, text: &ropey::Rope, machine: &Machine) -> Option<Self> {
        let parts = match &hint.label {
            InlayHintLabel::String(text) => vec![text.clone()],
            InlayHintLabel::LabelParts(parts) => parts.iter().map(|part| part.value.clone()).collect(),
        };
        let padding = (hint.padding_left == Some(true), hint.padding_right == Some(true));
        Some(Self { offset: to_offset(text, hint.position)?, parts, padding, hint, machine: machine.clone() })
    }

    /// Whether it is known where a part leads.
    pub fn has_target(&self, part: usize) -> bool {
        self.target(part).is_some()
    }

    /// Where a part leads.
    fn target(&self, part: usize) -> Option<Target> {
        let InlayHintLabel::LabelParts(parts) = &self.hint.label else { return None };
        let location = parts.get(part)?.location.as_ref()?;
        Some(Target { path: uri_to_path(&location.uri, &self.machine)?, range: location.range })
    }

    /// The tooltip of a part, or else the hint's (`getInlayTooltip`).
    fn tooltip(&self, part: Option<usize>) -> Option<Documentation> {
        let plain = |value: &String| MarkupContent { kind: MarkupKind::PlainText, value: value.clone() };
        let own = match &self.hint.label {
            InlayHintLabel::LabelParts(parts) => part.and_then(|part| parts.get(part)?.tooltip.as_ref()),
            InlayHintLabel::String(_) => None,
        };
        let content = match (own, &self.hint.tooltip) {
            (Some(InlayHintLabelPartTooltip::String(text)), _) | (None, Some(InlayHintTooltip::String(text))) => plain(text),
            (Some(InlayHintLabelPartTooltip::MarkupContent(content)), _) | (None, Some(InlayHintTooltip::MarkupContent(content))) => {
                content.clone()
            }
            (None, None) => return None,
        };
        Some(Documentation::new(HoverContents::Markup(content), DocumentationLayout::SignatureFirst))
    }
}

impl Client {
    fn hint_options(&self) -> Option<InlayHintOptions> {
        match self.capabilities().inlay_hint_provider? {
            OneOf::Left(supported) => supported.then(InlayHintOptions::default),
            OneOf::Right(InlayHintServerCapabilities::Options(options)) => Some(options),
            OneOf::Right(InlayHintServerCapabilities::RegistrationOptions(options)) => Some(options.inlay_hint_options),
        }
    }

    /// Whether a hint's parts may lead somewhere, or have tooltips, that the hint doesn't tell yet (`supportsInlayHintResolve`).
    pub fn resolves_inlay_hints(&self) -> bool {
        self.hint_options().is_some_and(|options| options.resolve_provider == Some(true))
    }

    /// Asks for an open file's hints; the answer has none if the server can't say now.
    pub fn inlay_hints(&self, path: &MachinePath) -> Option<impl Future<Output = Option<Vec<InlayHint>>> + Send + use<>> {
        self.hint_options()?;
        let text = self.text(path)?;
        let response = self.request::<request::InlayHintRequest>(InlayHintParams {
            work_done_progress_params: WorkDoneProgressParams::default(),
            text_document: TextDocumentIdentifier::new(path_to_uri(path).ok()?),
            range: Range::new(Position::new(0, 0), to_position(&text, text.len_chars())),
        });
        let machine = self.machine();
        Some(async move {
            let found = response.await.inspect_err(|error| log::debug!("inlay hints: {error}")).ok()?;
            let mut hints: Vec<_> =
                found.unwrap_or_default().into_iter().filter_map(|hint| InlayHint::new(hint, &text, &machine)).collect();
            hints.sort_by_key(|hint| hint.offset);
            Some(hints)
        })
    }

    /// What `find` finds in the hint, asking the server for the rest of it if there is nothing (`getOrResolve`).
    fn find_in_hint<T: Send + 'static>(
        &self,
        hint: &InlayHint,
        find: impl Fn(&InlayHint) -> Option<T> + Send + 'static,
    ) -> futures::future::BoxFuture<'static, Option<T>> {
        let found = find(hint);
        if found.is_some() || !self.resolves_inlay_hints() {
            return futures::future::ready(found).boxed();
        }
        let (hint, asked) = (hint.clone(), self.request::<request::InlayHintResolveRequest>(hint.hint.clone()));
        async move {
            let resolved = asked.await.inspect_err(|error| log::warn!("inlay hint: {error}")).ok()?;
            find(&InlayHint { hint: resolved, ..hint })
        }
        .boxed()
    }

    /// Where a part of a hint leads.
    pub fn inlay_hint_target(&self, hint: &InlayHint, part: usize) -> futures::future::BoxFuture<'static, Option<Target>> {
        self.find_in_hint(hint, move |hint| hint.target(part))
    }

    /// The tooltip for a part of a hint, or for all of it.
    pub fn inlay_hint_tooltip(&self, hint: &InlayHint, part: Option<usize>) -> futures::future::BoxFuture<'static, Option<Documentation>> {
        self.find_in_hint(hint, move |hint| hint.tooltip(part))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn hint(value: serde_json::Value) -> InlayHint {
        InlayHint::new(serde_json::from_value(value).unwrap(), &ropey::Rope::from_str("let 😀 = f(1);\n"), &Machine::Local).unwrap()
    }

    #[test]
    fn a_plain_label_is_one_part() {
        let found = hint(json!({"position": {"line": 0, "character": 6}, "label": ": i32", "paddingRight": true, "tooltip": "All"}));
        assert_eq!((found.offset, &found.parts[..], found.padding), (5, &[": i32".to_owned()][..], (false, true)));
        assert!(found.target(0).is_none());
        assert_eq!(found.tooltip(Some(0)), found.tooltip(None));
        assert!(found.tooltip(None).is_some());
    }

    #[test]
    fn parts_lead_somewhere_and_have_their_own_tooltips() {
        let location = json!({"uri": "file:///a.rs", "range": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 3}}});
        let label = json!([{"value": ": "}, {"value": "Vec", "location": location, "tooltip": {"kind": "markdown", "value": "*v*"}}]);
        let found = hint(json!({"position": {"line": 0, "character": 0}, "label": label}));
        assert_eq!(found.parts, [": ", "Vec"]);
        assert_eq!(found.target(0), None);
        assert_eq!(found.target(1).unwrap().range.start.line, 1);
        assert_eq!(found.tooltip(Some(0)), None);
        assert!(found.tooltip(Some(1)).is_some());
    }
}
