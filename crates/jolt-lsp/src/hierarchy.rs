// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/features/hierarchy/Lsp4jHierarchyItem.kt
// - platform/lsp-impl/src/impl/features/hierarchy/call/LspCallerTreeStructure.kt
// - platform/lsp-impl/src/impl/features/hierarchy/call/LspCalleeTreeStructure.kt
// - platform/lsp-impl/src/impl/features/hierarchy/type/LspSupertypesHierarchyTreeStructure.kt
// - platform/lsp-impl/src/impl/features/hierarchy/type/LspSubtypesHierarchyTreeStructure.kt

//! What calls a function and what it calls, and the types above and below a type.

use jolt_util::machine_path::{Machine, MachinePath, MachinePathBuf};
use lsp_types::*;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::client::Client;
use crate::{path_to_uri, uri_to_path};

/// How the items of a level relate to the one they are under.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Relation {
    Callers,
    Callees,
    Supertypes,
    Subtypes,
}

impl Relation {
    /// Whether it is of types rather than of calls.
    pub fn is_of_types(self) -> bool {
        matches!(self, Self::Supertypes | Self::Subtypes)
    }
}

/// A function or type in a hierarchy (`Lsp4jHierarchyItem`).
#[derive(Debug, Clone, PartialEq)]
pub struct HierarchyItem {
    pub name: String,
    pub kind: SymbolKind,
    pub detail: Option<String>,
    pub path: MachinePathBuf,
    /// Its name's range.
    pub range: Range,
    /// Where it calls the one it is under, for a caller.
    pub calls: Vec<Range>,
    /// The item as the server sent it, which it wants back.
    raw: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Fields {
    name: String,
    kind: SymbolKind,
    detail: Option<String>,
    uri: Uri,
    selection_range: Range,
}

impl HierarchyItem {
    /// None for an item that isn't in a file (`findFileByUri`).
    fn new(raw: Value, calls: Vec<Range>, machine: &Machine) -> Option<Self> {
        let fields = Fields::deserialize(&raw).inspect_err(|error| log::warn!("hierarchy item: {error}")).ok()?;
        let path = uri_to_path(&fields.uri, machine)?;
        Some(Self { name: fields.name, kind: fields.kind, detail: fields.detail, path, range: fields.selection_range, calls, raw })
    }
}

/// The items of an answer to `relation`'s request, each once (`distinct`).
fn items(relation: Relation, answer: Value, machine: &Machine) -> Vec<HierarchyItem> {
    let Value::Array(answers) = answer else { return Vec::new() };
    let mut items: Vec<HierarchyItem> = Vec::new();
    for mut answer in answers {
        let item = match relation {
            Relation::Callers => {
                let calls = Vec::deserialize(&answer["fromRanges"]).unwrap_or_default();
                HierarchyItem::new(answer["from"].take(), calls, machine)
            }
            Relation::Callees => HierarchyItem::new(answer["to"].take(), Vec::new(), machine),
            Relation::Supertypes | Relation::Subtypes => HierarchyItem::new(answer, Vec::new(), machine),
        };
        items.extend(item.filter(|item| !items.contains(item)));
    }
    items
}

/// A request whose items are kept as the server sent them.
macro_rules! raw_request {
    ($name:ident, $method:literal) => {
        enum $name {}
        impl request::Request for $name {
            type Params = Value;
            type Result = Value;
            const METHOD: &'static str = $method;
        }
    };
}
raw_request!(PrepareCalls, "textDocument/prepareCallHierarchy");
raw_request!(PrepareTypes, "textDocument/prepareTypeHierarchy");
raw_request!(IncomingCalls, "callHierarchy/incomingCalls");
raw_request!(OutgoingCalls, "callHierarchy/outgoingCalls");
raw_request!(Supertypes, "typeHierarchy/supertypes");
raw_request!(Subtypes, "typeHierarchy/subtypes");

impl Client {
    /// Whether the server knows calls, or types.
    pub fn has_hierarchy(&self, types: bool) -> bool {
        if types {
            return self.has_type_hierarchy();
        }
        !matches!(self.capabilities().call_hierarchy_provider, None | Some(CallHierarchyServerCapability::Simple(false)))
    }

    /// Asks what a hierarchy of the thing at a place in a file starts with (`fetchRootItem`).
    pub fn hierarchy_root(
        &self,
        types: bool,
        path: &MachinePath,
        position: Position,
    ) -> Option<impl Future<Output = Option<HierarchyItem>> + Send + use<>> {
        use futures::FutureExt as _;
        if !self.has_hierarchy(types) {
            return None;
        }
        let params = json!({"textDocument": {"uri": path_to_uri(path).ok()?}, "position": position});
        let answer = if types { self.request::<PrepareTypes>(params).boxed() } else { self.request::<PrepareCalls>(params).boxed() };
        let machine = self.machine();
        Some(async move {
            // A server may answer a place it has no hierarchy for with an error.
            let answer = answer.await.inspect_err(|error| log::debug!("hierarchy: {error}")).ok()?;
            items(Relation::Subtypes, answer, &machine).into_iter().next()
        })
    }

    /// Asks for the items under one (`fetchItems`); none if the server failed to say.
    pub fn hierarchy_under(
        &self,
        relation: Relation,
        item: &HierarchyItem,
    ) -> impl Future<Output = Option<Vec<HierarchyItem>>> + Send + use<> {
        use futures::FutureExt as _;
        let params = json!({"item": item.raw});
        let answer = match relation {
            Relation::Callers => self.request::<IncomingCalls>(params).boxed(),
            Relation::Callees => self.request::<OutgoingCalls>(params).boxed(),
            Relation::Supertypes => self.request::<Supertypes>(params).boxed(),
            Relation::Subtypes => self.request::<Subtypes>(params).boxed(),
        };
        let machine = self.machine();
        async move {
            let answer = answer.await.inspect_err(|error| log::warn!("hierarchy: {error}")).ok()?;
            Some(items(relation, answer, &machine))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_of_an_answer() {
        let range = |line: u32| json!({"start": {"line": line, "character": 0}, "end": {"line": line, "character": 3}});
        let item = |name: &str, uri: &str| json!({"name": name, "kind": 12, "uri": uri, "range": range(1), "selectionRange": range(1), "data": {"id": 7}});
        let answer = json!([
            {"from": item("a", "file:///p/a.rs"), "fromRanges": [range(4), range(5)]},
            {"from": item("b", "other:///p/b.rs"), "fromRanges": []},
            {"from": item("a", "file:///p/a.rs"), "fromRanges": [range(4), range(5)]},
        ]);
        let found = items(Relation::Callers, answer, &Machine::Local);
        assert_eq!(found.len(), 1);
        assert_eq!(
            (found[0].name.as_str(), found[0].path.as_path(), found[0].kind),
            ("a", MachinePath::new("/p/a.rs"), SymbolKind::FUNCTION)
        );
        assert_eq!(found[0].calls.iter().map(|range| range.start.line).collect::<Vec<_>>(), [4, 5]);
        assert_eq!(found[0].raw["data"]["id"], 7);
        assert_eq!(items(Relation::Subtypes, json!([item("T", "file:///p/a.rs")]), &Machine::Local)[0].name, "T");
        assert!(items(Relation::Subtypes, Value::Null, &Machine::Local).is_empty());
    }
}
