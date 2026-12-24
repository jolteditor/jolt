// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/features/highlighting/LspDocumentLinkCache.kt
// - platform/lsp-impl/src/impl/features/navigation/LspDocumentLinkReferenceProvider.kt

//! The parts of a file that lead somewhere, such as the address of a page (`textDocument/documentLink`).

use std::path::{Path, PathBuf};

use futures::FutureExt as _;
use lsp_types::{
    DocumentLinkClientCapabilities, DocumentLinkParams, PartialResultParams, Position, TextDocumentIdentifier, WorkDoneProgressParams,
    request::Request,
};
use serde::{Deserialize, Serialize};

use crate::client::Client;
use crate::{path_to_uri, to_range, uri_to_path};

/// The protocol's `DocumentLink`, whose target may be no proper address: that of an unfinished page, say.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Found {
    range: lsp_types::Range,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tooltip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    data: Option<serde_json::Value>,
}

enum FindLinks {}

impl Request for FindLinks {
    type Params = DocumentLinkParams;
    type Result = Option<Vec<Found>>;
    const METHOD: &'static str = "textDocument/documentLink";
}

enum ResolveLink {}

impl Request for ResolveLink {
    type Params = Found;
    type Result = Found;
    const METHOD: &'static str = "documentLink/resolve";
}

/// Where a link leads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    Web(String),
    /// A file or a folder, and the place in it.
    File(PathBuf, Position),
}

impl LinkTarget {
    /// None for a file that isn't there.
    fn new(uri: &str) -> Option<Self> {
        if is_web(uri) {
            return Some(Self::Web(uri.to_owned()));
        }
        let (address, fragment) = uri.split_once('#').unwrap_or((uri, ""));
        let path = uri_to_path(&address.parse().ok()?)?;
        if path.exists() {
            return Some(Self::File(path, place(fragment)));
        }
        // Some servers escape the sign before the fragment too.
        let (path, _) = path.to_str()?.rsplit_once('#')?;
        Path::new(path).exists().then(|| Self::File(path.into(), Position::default()))
    }
}

/// The place that the JSON and YAML servers write as `#line,column`, from 1 on.
fn place(fragment: &str) -> Position {
    let numbers = fragment.split_once(',').and_then(|(line, column)| Some((line.parse::<u32>().ok()?, column.parse::<u32>().ok()?)));
    numbers.map_or_else(Position::default, |(line, column)| Position::new(line.saturating_sub(1), column.saturating_sub(1)))
}

fn is_web(uri: &str) -> bool {
    uri.starts_with("http://") || uri.starts_with("https://")
}

/// Characters of a file that lead somewhere.
#[derive(Debug, Clone, PartialEq)]
pub struct DocumentLink {
    pub range: std::ops::Range<usize>,
    found: Found,
}

impl DocumentLink {
    /// What the server says it does.
    pub fn tooltip(&self) -> Option<&str> {
        self.found.tooltip.as_deref()
    }

    /// Whether it is known to lead to a web page.
    pub fn is_web(&self) -> bool {
        self.found.target.as_deref().is_some_and(is_web)
    }
}

pub(crate) fn capabilities() -> DocumentLinkClientCapabilities {
    DocumentLinkClientCapabilities { dynamic_registration: Some(false), tooltip_support: Some(true) }
}

impl Client {
    /// Asks for the links of an open file, in order; the answer has none if the server can't say now.
    pub fn document_links(&self, path: &Path) -> Option<impl Future<Output = Option<Vec<DocumentLink>>> + Send + use<>> {
        self.capabilities().document_link_provider?;
        let text = self.text(path)?;
        let response = self.request::<FindLinks>(DocumentLinkParams {
            text_document: TextDocumentIdentifier::new(path_to_uri(path).ok()?),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        });
        Some(async move {
            let found = response.await.inspect_err(|error| log::debug!("document links: {error}")).ok()?;
            let mut links: Vec<DocumentLink> = Vec::new();
            for found in found.unwrap_or_default() {
                let Some(range) = to_range(&text, found.range).filter(|range| !range.is_empty()) else { continue };
                let link = DocumentLink { range, found };
                if !links.contains(&link) {
                    links.push(link);
                }
            }
            links.sort_by_key(|link| link.range.start);
            Some(links)
        })
    }

    /// Where a link leads, asking the server if it hasn't said.
    pub fn link_target(&self, link: &DocumentLink) -> futures::future::BoxFuture<'static, Option<LinkTarget>> {
        if let Some(target) = link.found.target.clone() {
            return async move { LinkTarget::new(&target) }.boxed();
        }
        let resolved = self.request::<ResolveLink>(link.found.clone());
        async move {
            let found = resolved.await.inspect_err(|error| log::warn!("document link: {error}")).ok()?;
            LinkTarget::new(&found.target?)
        }
        .boxed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR"));
        let file = folder.join("Cargo.toml");
        let uri = path_to_uri(&file).unwrap().as_str().to_owned();
        let target = |end: &str| LinkTarget::new(&format!("{uri}{end}"));
        let place = |line, character| Some(LinkTarget::File(file.clone(), Position::new(line, character)));
        assert_eq!(target(""), place(0, 0));
        assert_eq!(target("#5,18"), place(4, 17));
        assert_eq!(target("#two"), place(0, 0));
        assert_eq!(target("%23two"), place(0, 0));
        assert_eq!(target("x"), None);
        assert_eq!(LinkTarget::new("https://example.com/#a"), Some(LinkTarget::Web("https://example.com/#a".into())));
        assert_eq!(LinkTarget::new("{{ page }}"), None);
        let folder_uri = path_to_uri(folder).unwrap();
        assert_eq!(LinkTarget::new(folder_uri.as_str()), Some(LinkTarget::File(folder.into(), Position::default())));
    }
}
