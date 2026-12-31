// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/features/workspaceSymbol/converters.kt
// - platform/lsp-impl/src/impl/features/workspaceSymbol/LspWorkspaceSymbolContributor.kt
// - platform/lsp-impl/src/impl/LspRequestExecutor.kt

//! What a project declares, by name (`workspace/symbol`).

use std::collections::HashSet;

use jolt_util::machine_path::{Machine, MachinePathBuf};
use lsp_types::*;
use serde::Serialize;

use crate::client::Client;
use crate::uri_to_path;

/// Something declared in a file.
#[derive(Debug, Clone, PartialEq)]
pub struct Symbol {
    pub name: String,
    pub kind: SymbolKind,
    /// What it is in.
    pub container: Option<String>,
    pub deprecated: bool,
    pub path: MachinePathBuf,
    /// None if the server gives only the file.
    pub range: Option<Range>,
}

/// `LspSymbolKindCustomizer.supportedKinds`: all there are.
pub(crate) const KINDS: [SymbolKind; 26] = [
    SymbolKind::FILE,
    SymbolKind::MODULE,
    SymbolKind::NAMESPACE,
    SymbolKind::PACKAGE,
    SymbolKind::CLASS,
    SymbolKind::METHOD,
    SymbolKind::PROPERTY,
    SymbolKind::FIELD,
    SymbolKind::CONSTRUCTOR,
    SymbolKind::ENUM,
    SymbolKind::INTERFACE,
    SymbolKind::FUNCTION,
    SymbolKind::VARIABLE,
    SymbolKind::CONSTANT,
    SymbolKind::STRING,
    SymbolKind::NUMBER,
    SymbolKind::BOOLEAN,
    SymbolKind::ARRAY,
    SymbolKind::OBJECT,
    SymbolKind::KEY,
    SymbolKind::NULL,
    SymbolKind::ENUM_MEMBER,
    SymbolKind::STRUCT,
    SymbolKind::EVENT,
    SymbolKind::OPERATOR,
    SymbolKind::TYPE_PARAMETER,
];

/// The request with what rust-analyzer adds to it (`workspace/symbol` in its `lsp-extensions.md`); other
/// servers leave that alone. By itself, it looks for types only.
enum Symbols {}

#[derive(Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct SymbolsParams {
    query: String,
    search_scope: String,
    search_kind: String,
}

impl request::Request for Symbols {
    type Params = SymbolsParams;
    type Result = Option<WorkspaceSymbolResponse>;
    const METHOD: &'static str = "workspace/symbol";
}

impl Client {
    /// Asks for what is named like `query`. A server may find more than types though only they are asked for.
    /// With `libraries`, those of what the project uses count too.
    pub fn symbols(&self, query: &str, only_types: bool, libraries: bool) -> Option<impl Future<Output = Vec<Symbol>> + Send + use<>> {
        if matches!(self.capabilities().workspace_symbol_provider, None | Some(OneOf::Left(false))) {
            return None;
        }
        let response = self.request::<Symbols>(SymbolsParams {
            query: query.to_owned(),
            search_scope: if libraries { "workspaceAndDependencies" } else { "workspace" }.into(),
            search_kind: if only_types { "onlyTypes" } else { "allSymbols" }.into(),
        });
        let machine = self.machine();
        Some(async move {
            let found = response.await.inspect_err(|error| log::debug!("symbols: {error}")).ok().flatten();
            found.map(|found| symbols(found, &machine)).unwrap_or_default()
        })
    }
}

/// `toWorkspaceSymbol`, each once.
fn symbols(response: WorkspaceSymbolResponse, machine: &Machine) -> Vec<Symbol> {
    let is_deprecated = |tags: Option<Vec<SymbolTag>>| tags.is_some_and(|tags| tags.contains(&SymbolTag::DEPRECATED));
    #[allow(deprecated)]
    let found: Vec<_> = match response {
        WorkspaceSymbolResponse::Flat(found) => found
            .into_iter()
            .filter_map(|found| {
                Some(Symbol {
                    path: uri_to_path(&found.location.uri, machine)?,
                    range: Some(found.location.range),
                    deprecated: found.deprecated == Some(true) || is_deprecated(found.tags),
                    container: found.container_name,
                    name: found.name,
                    kind: found.kind,
                })
            })
            .collect(),
        WorkspaceSymbolResponse::Nested(found) => found
            .into_iter()
            .filter_map(|found| {
                let (uri, range) = match found.location {
                    OneOf::Left(location) => (location.uri, Some(location.range)),
                    OneOf::Right(file) => (file.uri, None),
                };
                Some(Symbol {
                    path: uri_to_path(&uri, machine)?,
                    range,
                    deprecated: is_deprecated(found.tags),
                    container: found.container_name,
                    name: found.name,
                    kind: found.kind,
                })
            })
            .collect(),
    };
    let found = found.into_iter().map(split_name);
    let mut seen = HashSet::new();
    let place = |symbol: &Symbol| symbol.range.map(|range| (range.start.line, range.start.character));
    found.filter(|symbol| seen.insert((symbol.path.clone(), place(symbol), symbol.name.clone()))).collect()
}

/// gopls puts a member's type before its name, which then isn't found from its start.
fn split_name(mut symbol: Symbol) -> Symbol {
    if matches!(symbol.kind, SymbolKind::METHOD | SymbolKind::FIELD)
        && let Some((of, name)) = symbol.name.rsplit_once('.')
        && !of.is_empty()
        && !name.is_empty()
    {
        symbol.container = Some(symbol.container.map_or_else(|| of.to_owned(), |container| format!("{container}.{of}")));
        symbol.name = name.to_owned();
    }
    symbol
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn both_kinds_of_answers() {
        let range = json!({"start": {"line": 1, "character": 2}, "end": {"line": 1, "character": 5}});
        let place = json!({"uri": "file:///p/a%20b.rs", "range": range});
        let old = json!([
            {"name": "one", "kind": 12, "location": place, "containerName": "a", "deprecated": true},
            {"name": "one", "kind": 12, "location": place},
            {"name": "remote", "kind": 5, "location": {"uri": "jar:///a", "range": range}},
        ]);
        let found = symbols(serde_json::from_value(old).unwrap(), &Machine::Local);
        let [one] = &found[..] else { panic!("one symbol: {found:?}") };
        assert_eq!((one.name.as_str(), one.kind, one.container.as_deref(), one.deprecated), ("one", SymbolKind::FUNCTION, Some("a"), true));
        assert_eq!(
            (one.path.as_path(), one.range.map(|range| range.start)),
            (jolt_util::machine_path::MachinePath::new("/p/a b.rs"), Some(Position::new(1, 2)))
        );
        let new = json!([{"name": "Two", "kind": 5, "location": {"uri": "file:///p/b.rs"}, "tags": [1]}]);
        let found = symbols(serde_json::from_value(new).unwrap(), &Machine::Local);
        assert_eq!(found.iter().map(|two| (two.range, two.deprecated)).collect::<Vec<_>>(), [(None, true)]);
        let member = json!([{"name": "Circle.Area", "kind": 6, "location": place, "containerName": "b.com/shapes"}]);
        let found = symbols(serde_json::from_value(member).unwrap(), &Machine::Local);
        assert_eq!((found[0].name.as_str(), found[0].container.as_deref()), ("Area", Some("b.com/shapes.Circle")));
    }
}
