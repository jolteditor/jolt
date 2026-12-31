// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lsp/src/api/customization/LspIntentionAction.kt.

//! The changes of files that a server asks for (`WorkspaceEdit`), read by types of Jolt's own: those
//! of `lsp-types` lose which edits are snippets.

use std::collections::BTreeMap;
use std::ops::Range;

use jolt_util::machine_path::{Machine, MachinePathBuf};
use lsp_types::{InsertTextFormat, TextEdit, Uri};
use ropey::Rope;
use serde::Deserialize;
use serde_json::Value;

use crate::{to_range, uri_to_path};

/// A change of a server's edit, in the order to make them.
#[derive(Debug, Clone, PartialEq)]
pub enum FileChange {
    /// `version` is that of the text the edits are for, if the server says it.
    Edit { path: MachinePathBuf, version: Option<i32>, edits: Vec<FileEdit> },
    /// Makes an empty file.
    Create { path: MachinePathBuf, overwrite: bool, ignore_if_exists: bool },
    /// Renames or moves a file or folder.
    Rename { old: MachinePathBuf, new: MachinePathBuf, overwrite: bool, ignore_if_exists: bool },
    /// Deletes a file, or a folder with what is in it if that is said.
    Delete { path: MachinePathBuf, recursive: bool, ignore_if_not_exists: bool },
}

/// Changes that a server asks for by itself, and what it calls them.
#[derive(Debug, Clone, PartialEq)]
pub struct ServerEdit {
    pub label: Option<String>,
    pub changes: Vec<FileChange>,
}

/// What replaces a range of a file's text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEdit {
    pub range: lsp_types::Range,
    pub new_text: String,
    /// The text has places to fill in, in the snippet syntax.
    pub is_snippet: bool,
}

/// A `TextEdit`, a `SnippetTextEdit` (LSP 3.18) or rust-analyzer's own kind of that.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawEdit {
    range: lsp_types::Range,
    new_text: Option<String>,
    insert_text_format: Option<InsertTextFormat>,
    snippet: Option<RawSnippet>,
}

#[derive(Deserialize)]
struct RawSnippet {
    value: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawDocument {
    uri: Uri,
    version: Option<i32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawDocumentEdit {
    text_document: RawDocument,
    edits: Vec<RawEdit>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct Options {
    overwrite: bool,
    ignore_if_exists: bool,
    recursive: bool,
    ignore_if_not_exists: bool,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum Operation {
    Create {
        uri: Uri,
        options: Option<Options>,
    },
    #[serde(rename_all = "camelCase")]
    Rename {
        old_uri: Uri,
        new_uri: Uri,
        options: Option<Options>,
    },
    Delete {
        uri: Uri,
        options: Option<Options>,
    },
}

#[derive(Deserialize)]
#[serde(untagged)]
enum DocumentChange {
    Operation(Operation),
    Edit(RawDocumentEdit),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawWorkspaceEdit {
    changes: Option<BTreeMap<String, Vec<RawEdit>>>,
    document_changes: Option<Vec<DocumentChange>>,
}

impl From<RawEdit> for FileEdit {
    fn from(edit: RawEdit) -> Self {
        let is_snippet = edit.snippet.is_some() || edit.insert_text_format == Some(InsertTextFormat::SNIPPET);
        let new_text = edit.snippet.map(|snippet| snippet.value).or(edit.new_text).unwrap_or_default();
        Self { range: edit.range, new_text, is_snippet }
    }
}

/// The changes of a server's edit (a `WorkspaceEdit`), or why they can't be made.
pub fn file_changes(edit: Value, machine: &Machine) -> Result<Vec<FileChange>, String> {
    let edit: RawWorkspaceEdit = serde_json::from_value(edit).map_err(|error| error.to_string())?;
    let path = |uri: &Uri| uri_to_path(uri, machine).ok_or_else(|| format!("{} is no file", uri.as_str()));
    let edits = |edits: Vec<RawEdit>| edits.into_iter().map(FileEdit::from).collect();
    let (changes, document_changes) = (edit.changes.unwrap_or_default(), edit.document_changes.unwrap_or_default());
    if !changes.is_empty() && !document_changes.is_empty() {
        return Err("the changes are given twice".into());
    }
    let mut found = Vec::new();
    for (uri, of_file) in changes {
        let uri = uri.parse::<Uri>().map_err(|error| format!("{uri}: {error}"))?;
        found.push(FileChange::Edit { path: path(&uri)?, version: None, edits: edits(of_file) });
    }
    for change in document_changes {
        found.push(match change {
            DocumentChange::Edit(RawDocumentEdit { text_document: RawDocument { uri, version }, edits: of_file }) => {
                FileChange::Edit { path: path(&uri)?, version, edits: edits(of_file) }
            }
            DocumentChange::Operation(Operation::Create { uri, options }) => {
                let Options { overwrite, ignore_if_exists, .. } = options.unwrap_or_default();
                FileChange::Create { path: path(&uri)?, overwrite, ignore_if_exists }
            }
            DocumentChange::Operation(Operation::Rename { old_uri, new_uri, options }) => {
                let Options { overwrite, ignore_if_exists, .. } = options.unwrap_or_default();
                FileChange::Rename { old: path(&old_uri)?, new: path(&new_uri)?, overwrite, ignore_if_exists }
            }
            DocumentChange::Operation(Operation::Delete { uri, options }) => {
                let Options { recursive, ignore_if_not_exists, .. } = options.unwrap_or_default();
                FileChange::Delete { path: path(&uri)?, recursive, ignore_if_not_exists }
            }
        });
    }
    Ok(found)
}

/// Edits as character ranges of `text`, in order; none if one is outside the text or they overlap.
/// Each range is of the text before all of them.
pub fn placed_edits(text: &Rope, edits: &[FileEdit]) -> Option<Vec<(Range<usize>, FileEdit)>> {
    let placed = |edit: &FileEdit| {
        let new_text = edit.new_text.replace("\r\n", "\n");
        Some((to_range(text, edit.range)?, FileEdit { new_text, ..edit.clone() }))
    };
    let mut found = edits.iter().map(placed).collect::<Option<Vec<_>>>()?;
    // Insertions at one place stay in the server's order, before what is replaced there.
    found.sort_by_key(|(range, _)| (range.start, range.end));
    found.is_sorted_by(|(first, _), (second, _)| first.end <= second.start).then_some(found)
}

/// Plain edits as character ranges of `text` with what replaces them, as [`placed_edits`] finds them.
pub(crate) fn text_edits(text: &Rope, edits: &[TextEdit]) -> Option<Vec<(Range<usize>, String)>> {
    let edit = |edit: &TextEdit| FileEdit { range: edit.range, new_text: edit.new_text.clone(), is_snippet: false };
    let placed = placed_edits(text, &edits.iter().map(edit).collect::<Vec<_>>())?;
    Some(placed.into_iter().map(|(range, edit)| (range, edit.new_text)).collect())
}

/// `text` after `edits`, which are in order.
pub fn edited(text: &Rope, edits: &[(Range<usize>, String)]) -> String {
    let mut result = String::with_capacity(text.len_bytes());
    let mut from = 0;
    for (range, new) in edits {
        result.extend(text.slice(from..range.start).chunks());
        result.push_str(new);
        from = range.end;
    }
    result.extend(text.slice(from..).chunks());
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use lsp_types::Position;
    use serde_json::json;

    fn range(start: (u32, u32), end: (u32, u32)) -> lsp_types::Range {
        lsp_types::Range::new(Position::new(start.0, start.1), Position::new(end.0, end.1))
    }

    fn edit(start: (u32, u32), end: (u32, u32), text: &str) -> TextEdit {
        TextEdit::new(range(start, end), text.into())
    }

    #[test]
    fn edits_are_put_in_order() {
        let text = Rope::from_str("ab\ncd\n");
        let edits = [edit((1, 0), (1, 1), "x\r\ny"), edit((0, 0), (0, 0), "1"), edit((0, 0), (0, 0), "2")];
        assert_eq!(edited(&text, &text_edits(&text, &edits).unwrap()), "12ab\nx\nyd\n");
        assert_eq!(text_edits(&text, &edits).unwrap(), [(0..0, "1".into()), (0..0, "2".into()), (3..4, "x\ny".into())]);
        assert_eq!(text_edits(&text, &[edit((0, 0), (0, 2), ""), edit((0, 1), (1, 0), "")]), None);
        assert_eq!(text_edits(&text, &[edit((7, 0), (7, 1), "")]), None);
    }

    #[test]
    fn changes_of_files() {
        let start = json!({"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}});
        let edits = json!([{"range": start, "newText": "a"}]);
        let (a, b) = (MachinePathBuf::from("/p/a.rs"), MachinePathBuf::from("/p/b.rs"));
        let made = file_changes(
            json!({"documentChanges": [
                {"kind": "create", "uri": "file:///p/a.rs"},
                {"textDocument": {"uri": "file:///p/a.rs", "version": 3}, "edits": edits},
                {"kind": "rename", "oldUri": "file:///p/a.rs", "newUri": "file:///p/b.rs", "options": {"overwrite": true}},
                {"kind": "delete", "uri": "file:///p/b.rs", "options": {"recursive": true}},
            ]}),
            &Machine::Local,
        );
        let of_text = |version| {
            let edits = vec![FileEdit { range: range((0, 0), (0, 0)), new_text: "a".into(), is_snippet: false }];
            FileChange::Edit { path: a.clone(), version, edits }
        };
        let expected = [
            FileChange::Create { path: a.clone(), overwrite: false, ignore_if_exists: false },
            of_text(Some(3)),
            FileChange::Rename { old: a.clone(), new: b.clone(), overwrite: true, ignore_if_exists: false },
            FileChange::Delete { path: b, recursive: true, ignore_if_not_exists: false },
        ];
        assert_eq!(made.unwrap(), expected);
        assert_eq!(file_changes(json!({"changes": {"file:///p/a.rs": edits}}), &Machine::Local).unwrap(), [of_text(None)]);
        assert!(file_changes(json!({"changes": {"untitled:a": edits}}), &Machine::Local).is_err());
    }

    #[test]
    fn snippets_of_either_kind() {
        let start = json!({"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}});
        let edits = json!([
            {"range": start, "snippet": {"kind": "snippet", "value": "$0a"}},
            {"range": start, "newText": "$0b", "insertTextFormat": 2},
            {"range": start, "newText": "$c", "annotationId": "x"},
        ]);
        let document = json!({"uri": "file:///p/a.rs", "version": null});
        let made = file_changes(json!({"documentChanges": [{"textDocument": document, "edits": edits}]}), &Machine::Local).unwrap();
        let [FileChange::Edit { edits, .. }] = &made[..] else { panic!("{made:?}") };
        let found: Vec<_> = edits.iter().map(|edit| (edit.new_text.as_str(), edit.is_snippet)).collect();
        assert_eq!(found, [("$0a", true), ("$0b", true), ("$c", false)]);
    }
}
