// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/features/navigation/LspImplicitReferenceProvider.kt
// - platform/lsp-impl/src/impl/features/navigation/LspDefinitionSymbol.kt
// - platform/lsp-impl/src/impl/features/navigation/LspGotoImplementation.kt
// - platform/lsp-impl/src/impl/features/usages/LspUsageSearcher.kt
// - platform/lsp-impl/src/impl/features/highlighting/LspHighlightUsagesHandlerFactory.kt
// - platform/lsp-impl/src/impl/util/Lsp4jConverters.kt

//! Where the thing at a place is defined, implemented and used.

use std::ops::Range;

use futures::FutureExt as _;
use jolt_util::machine_path::{Machine, MachinePath, MachinePathBuf};
use lsp_types::*;
use ropey::Rope;

use crate::client::Client;
use crate::{path_to_uri, to_offset, to_position, to_range, uri_to_path};

/// clangd's own request.
enum SwitchSourceHeader {}

impl request::Request for SwitchSourceHeader {
    type Params = TextDocumentIdentifier;
    type Result = Option<Uri>;
    const METHOD: &'static str = "textDocument/switchSourceHeader";
}

/// What to look for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Destination {
    Definition,
    TypeDefinition,
    Implementation,
}

/// A place in a file, which may be one that isn't open.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub path: MachinePathBuf,
    /// The name's range there.
    pub range: lsp_types::Range,
}

/// `getTargetPresentableText`'s `TARGET_PRESENTABLE_TEXT_MAX_LENGTH`.
const MAX_TARGET_TEXT: usize = 20;

impl Target {
    fn file_name(&self) -> String {
        self.path.file_name().unwrap_or_default().to_string_lossy().into_owned()
    }

    /// What is there in the file's text (`getTargetPresentableText`).
    pub fn presentable_text(&self, text: &Rope) -> String {
        let Some(range) = to_range(text, self.range) else { return self.file_name() };
        if range.is_empty() {
            if text.len_chars() <= range.start {
                return self.file_name();
            }
            let end = text.len_chars().min(range.start + MAX_TARGET_TEXT);
            return format!("{}\u{2026}", text.slice(range.start..end));
        }
        // `StringUtil.shortenTextWithEllipsis` with no suffix.
        match range.len() > MAX_TARGET_TEXT {
            true => format!("{}...", text.slice(range.start..range.start + MAX_TARGET_TEXT - 3)),
            false => text.slice(range).to_string(),
        }
    }

    /// `getLocationText`.
    pub fn location_text(&self) -> String {
        format!("{}:{}:{}", self.file_name(), self.range.start.line + 1, self.range.start.character + 1)
    }

    /// The word at the target (`LspImplementationTargetElement.getName`).
    pub fn name(&self, text: &Rope) -> String {
        to_offset(text, self.range.start).and_then(|offset| word_at(text, offset)).unwrap_or_else(|| self.file_name())
    }
}

/// The word around the offset, unless it touches none (`wordAt`).
pub fn word_at(text: &Rope, offset: usize) -> Option<String> {
    word_range(text, offset).map(|range| text.slice(range).to_string())
}

pub(crate) fn word_range(text: &Rope, offset: usize) -> Option<Range<usize>> {
    let is_part = |character: char| character.is_alphanumeric() || matches!(character, '_' | '$');
    let offset = offset.min(text.len_chars());
    let before = text.chars_at(offset).reversed().take_while(|character| is_part(*character)).count();
    let after = text.chars_at(offset).take_while(|character| is_part(*character)).count();
    (before + after > 0).then(|| offset - before..offset + after)
}

/// What a place refers to.
#[derive(Debug, Clone, PartialEq)]
pub struct Reference {
    /// The text that refers to it.
    pub range: Range<usize>,
    /// Where that leads; nowhere if the place is itself the declaration.
    pub targets: Vec<Target>,
}

/// A server's answer about a place.
#[derive(Debug, Clone, PartialEq)]
struct Link {
    origin: Option<Range<usize>>,
    target: Target,
    /// All of what is declared there, if the server says so.
    whole: Option<lsp_types::Range>,
}

/// One server's answer about a place.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Links(Vec<Link>);

impl Links {
    pub(crate) fn new(response: GotoDefinitionResponse, text: &Rope, machine: &Machine) -> Self {
        let links = match response {
            GotoDefinitionResponse::Scalar(location) => vec![to_link(location)],
            GotoDefinitionResponse::Array(locations) => locations.into_iter().map(to_link).collect(),
            GotoDefinitionResponse::Link(links) => links,
        };
        let links = links.into_iter().filter_map(|link| {
            let origin = match link.origin_selection_range {
                Some(range) => Some(to_range(text, range)?),
                None => None,
            };
            // Only files, so far (`findFileByUri`).
            let whole = Some(link.target_range).filter(|range| *range != link.target_selection_range);
            Some(Link {
                origin,
                target: Target { path: uri_to_path(&link.target_uri, machine)?, range: link.target_selection_range },
                whole,
            })
        });
        Self(links.collect())
    }

    /// The targets, each with the range of all that is declared there, if the server says it.
    pub fn into_declarations(self) -> impl Iterator<Item = (Target, Option<lsp_types::Range>)> {
        self.0.into_iter().map(|link| (link.target, link.whole))
    }

    pub fn into_targets(self) -> Vec<Target> {
        self.0.into_iter().map(|link| link.target).collect()
    }

    /// Whether the server led to the place asked about: it is on the declaration (`isSelfDefinition`).
    fn is_self(&self, path: &MachinePath, text: &Rope, offset: usize) -> bool {
        let [Link { origin, target, .. }] = &self.0[..] else { return false };
        let Some(range) = to_range(text, target.range).filter(|_| target.path == path) else { return false };
        match origin {
            Some(origin) => *origin == range,
            // More than a line is likely all of the declaration, with other things in it.
            None => target.range.start.line == target.range.end.line && (range.start..=range.end).contains(&offset),
        }
    }
}

/// `Location.toLocationLink`.
fn to_link(Location { uri, range }: Location) -> LocationLink {
    LocationLink { origin_selection_range: None, target_uri: uri, target_range: range, target_selection_range: range }
}

/// Puts the servers' answers about `offset` of a file together (`createResolvedReference`). With
/// `declarations`, a place that is the declaration itself has a reference without targets.
pub fn resolve(answers: Vec<Links>, path: &MachinePath, text: &Rope, offset: usize, declarations: bool) -> Option<Reference> {
    let answers = answers.into_iter().filter(|links| !links.0.is_empty());
    let (own, others): (Vec<_>, Vec<_>) = answers.partition(|links| declarations && links.is_self(path, text, offset));
    if others.is_empty() {
        let ranges = own.iter().flat_map(|links| &links.0).filter_map(|link| to_range(text, link.target.range));
        let range = ranges.reduce(union)?;
        return Some(Reference { range, targets: Vec::new() });
    }
    // `buildNavigationReference`: between two references, the one to the right counts.
    let links: Vec<_> = others.into_iter().flat_map(|links| links.0).collect();
    let right = links.iter().any(|link| link.origin.as_ref().is_some_and(|origin| origin.end > offset));
    let mut range: Option<Range<usize>> = None;
    let mut targets = Vec::new();
    for link in links {
        let origin = link.origin.unwrap_or(offset..offset);
        if right && origin.end <= offset {
            continue;
        }
        range = Some(range.map_or(origin.clone(), |range| union(range, origin)));
        if !targets.contains(&link.target) {
            targets.push(link.target);
        }
    }
    Some(Reference { range: range?, targets })
}

fn union(a: Range<usize>, b: Range<usize>) -> Range<usize> {
    a.start.min(b.start)..a.end.max(b.end)
}

impl Client {
    fn finds(&self, destination: Destination) -> bool {
        let capabilities = self.capabilities();
        match destination {
            Destination::Definition => !matches!(capabilities.definition_provider, None | Some(OneOf::Left(false))),
            Destination::TypeDefinition => {
                !matches!(capabilities.type_definition_provider, None | Some(TypeDefinitionProviderCapability::Simple(false)))
            }
            Destination::Implementation => {
                !matches!(capabilities.implementation_provider, None | Some(ImplementationProviderCapability::Simple(false)))
            }
        }
    }

    /// Asks where the thing at `offset` of an open file leads.
    pub fn links(&self, destination: Destination, path: &MachinePath, offset: usize) -> Option<impl Future<Output = Links> + Send + use<>> {
        if !self.finds(destination) {
            return None;
        }
        let text = self.text(path)?;
        let params = GotoDefinitionParams {
            text_document_position_params: self.place(path, &text, offset)?,
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        };
        let response = match destination {
            Destination::Definition => self.request::<request::GotoDefinition>(params).boxed(),
            Destination::TypeDefinition => self.request::<request::GotoTypeDefinition>(params).boxed(),
            Destination::Implementation => self.request::<request::GotoImplementation>(params).boxed(),
        };
        let machine = self.machine();
        Some(async move {
            let found = response.await.inspect_err(|error| log::debug!("{destination:?}: {error}")).ok().flatten();
            found.map(|found| Links::new(found, &text, &machine)).unwrap_or_default()
        })
    }

    /// The source file of a header, or the header of a source file, if the server knows such.
    pub fn source_or_header(&self, path: &MachinePath) -> Option<impl Future<Output = Option<MachinePathBuf>> + Send + use<>> {
        if !self.config().switches_source_and_header {
            return None;
        }
        let response = self.request::<SwitchSourceHeader>(TextDocumentIdentifier::new(path_to_uri(path).ok()?));
        let machine = self.machine();
        Some(async move {
            let found = response.await.inspect_err(|error| log::debug!("the source or header: {error}")).ok().flatten()?;
            uri_to_path(&found, &machine)
        })
    }

    /// Whether the server finds usages (`isFindReferencesEnabledFor`).
    pub fn finds_usages(&self) -> bool {
        !matches!(self.capabilities().references_provider, None | Some(OneOf::Left(false)))
    }

    /// Asks for the usages of the thing at `offset` of an open file, without its declaration.
    pub fn usages(&self, path: &MachinePath, offset: usize) -> Option<impl Future<Output = Vec<Target>> + Send + use<>> {
        if !self.finds_usages() {
            return None;
        }
        let response = self.request::<request::References>(ReferenceParams {
            text_document_position: self.place(path, &self.text(path)?, offset)?,
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
            context: ReferenceContext { include_declaration: false },
        });
        let machine = self.machine();
        Some(async move {
            let found = response.await.inspect_err(|error| log::debug!("usages: {error}")).ok().flatten().unwrap_or_default();
            let mut targets: Vec<Target> = Vec::new();
            let mut seen = std::collections::HashSet::new();
            for Location { uri, range } in found {
                let place = (range.start.line, range.start.character, range.end.line, range.end.character);
                if let Some(path) = uri_to_path(&uri, &machine).filter(|path| seen.insert((path.clone(), place))) {
                    targets.push(Target { path, range });
                }
            }
            targets
        })
    }

    /// Asks where the thing at `offset` of an open file is used in it, and whether it is written there.
    pub fn occurrences(&self, path: &MachinePath, offset: usize) -> Option<impl Future<Output = Vec<(Range<usize>, bool)>> + Send + use<>> {
        if matches!(self.capabilities().document_highlight_provider, None | Some(OneOf::Left(false))) {
            return None;
        }
        let text = self.text(path)?;
        let response = self.request::<request::DocumentHighlightRequest>(DocumentHighlightParams {
            text_document_position_params: self.place(path, &text, offset)?,
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        });
        Some(async move {
            let found = response.await.inspect_err(|error| log::debug!("occurrences: {error}")).ok().flatten().unwrap_or_default();
            let place = |found: DocumentHighlight| Some((to_range(&text, found.range)?, found.kind == Some(DocumentHighlightKind::WRITE)));
            found.into_iter().filter_map(place).collect()
        })
    }

    pub(crate) fn place(&self, path: &MachinePath, text: &Rope, offset: usize) -> Option<TextDocumentPositionParams> {
        Some(TextDocumentPositionParams::new(TextDocumentIdentifier::new(path_to_uri(path).ok()?), to_position(text, offset)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const PATH: &str = "/project/a.rs";

    fn text() -> Rope {
        Rope::from_str("let one = 1;\nuse one++;\n")
    }

    fn range(line: u32, start: u32, end: u32) -> serde_json::Value {
        json!({"start": {"line": line, "character": start}, "end": {"line": line, "character": end}})
    }

    fn links(response: serde_json::Value) -> Links {
        Links::new(serde_json::from_value(response).unwrap(), &text(), &Machine::Local)
    }

    fn found(answers: Vec<Links>, offset: usize, declarations: bool) -> Option<(Range<usize>, usize)> {
        resolve(answers, MachinePath::new(PATH), &text(), offset, declarations).map(|found| (found.range, found.targets.len()))
    }

    fn link(origin: serde_json::Value, target: serde_json::Value) -> serde_json::Value {
        json!({"originSelectionRange": origin, "targetUri": "file:///project/a.rs", "targetRange": target, "targetSelectionRange": target})
    }

    #[test]
    fn a_usage_leads_to_the_declaration() {
        let answer = links(json!([link(range(1, 4, 7), range(0, 4, 7))]));
        assert_eq!(found(vec![answer.clone()], 18, true), Some((17..20, 1)));
        // Two servers that agree lead to one place.
        assert_eq!(found(vec![answer.clone(), answer], 18, true), Some((17..20, 1)));
        // Without a range, only the place asked about refers to it.
        let answer = links(json!({"uri": "file:///project/a.rs", "range": range(0, 4, 7)}));
        assert_eq!(found(vec![answer], 18, true), Some((18..18, 1)));
        assert_eq!(found(vec![links(json!([]))], 18, true), None);
    }

    #[test]
    fn a_declaration_has_no_targets() {
        for answer in [link(range(0, 4, 7), range(0, 4, 7)), json!({"uri": "file:///project/a.rs", "range": range(0, 4, 7)})] {
            let answer = links(json!([answer]));
            assert_eq!(found(vec![answer.clone()], 5, true), Some((4..7, 0)));
            assert_eq!(found(vec![answer], 5, false).map(|found| found.1), Some(1));
        }
        // All of a declaration around the place is not it.
        let whole = json!({"start": {"line": 0, "character": 0}, "end": {"line": 1, "character": 9}});
        let answer = links(json!({"uri": "file:///project/a.rs", "range": whole}));
        assert_eq!(found(vec![answer], 18, true), Some((18..18, 1)));
    }

    #[test]
    fn the_reference_to_the_right_counts() {
        let answer = links(json!([link(range(1, 4, 7), range(0, 4, 7)), link(range(1, 7, 9), range(0, 0, 3))]));
        assert_eq!(found(vec![answer], 20, true), Some((20..22, 1)));
    }

    #[test]
    fn targets_show_their_text() {
        let target = |range| Target { path: PATH.into(), range: serde_json::from_value(range).unwrap() };
        assert_eq!(target(range(0, 4, 7)).presentable_text(&text()), "one");
        assert_eq!(target(range(0, 4, 7)).location_text(), "a.rs:1:5");
        assert_eq!(target(range(1, 0, 0)).presentable_text(&text()), "use one++;\n\u{2026}");
        assert_eq!(target(range(2, 0, 0)).presentable_text(&text()), "a.rs");
        assert_eq!(target(range(1, 5, 5)).name(&text()), "one");
        let long = Rope::from_str("abcdefghijklmnopqrstuvwxyz");
        assert_eq!(target(range(0, 0, 26)).presentable_text(&long), "abcdefghijklmnopq...");
        assert_eq!(word_at(&text(), 24), None);
    }
}
