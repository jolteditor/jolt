// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/features/quickFix/LspQuickFixSet.kt
// - platform/lsp-impl/src/impl/features/intention/LspIntentionActionService.kt
// - platform/lsp-impl/src/impl/features/LspExecuteCommand.kt
// - platform/lsp/src/api/customization/LspIntentionAction.kt

//! What a server offers to do at a place: fixes for its diagnostics and other actions
//! (`textDocument/codeAction`), and the edits they make.

use std::ops::Range;
use std::path::{Path, PathBuf};

use lsp_types::*;
use ropey::Rope;

use crate::client::{Client, Failure};
use crate::documents::Highlighting;
use crate::{path_to_uri, to_position, to_range, uri_to_path};

/// `LspQuickFixSet.MAX_QUICK_FIXES`.
const MAX_QUICK_FIXES: usize = 8;
/// The `LspIntentionActionWrapper`s registered.
const MAX_INTENTIONS: usize = 15;

/// Something a server can do.
#[derive(Debug, Clone, PartialEq)]
pub struct Action {
    pub title: String,
    action: CodeAction,
    /// What it fixes, if that is a problem that a check of the saved files found.
    pub solves: Option<Diagnostic>,
}

/// A change of an action, in the order to make them.
#[derive(Debug, Clone, PartialEq)]
pub enum FileChange {
    /// `version` is that of the text the edits are for, if the server says it.
    Edit { path: PathBuf, version: Option<i32>, edits: Vec<TextEdit> },
    /// Makes an empty file.
    Create(PathBuf),
}

impl Client {
    fn action_kinds(&self) -> Option<Option<Vec<CodeActionKind>>> {
        match self.capabilities().code_action_provider? {
            CodeActionProviderCapability::Simple(supported) => supported.then_some(None),
            CodeActionProviderCapability::Options(options) => Some(options.code_action_kinds),
        }
    }

    /// Asks for the fixes of a problem in an open file, if the server has any to give.
    pub fn quick_fixes(
        &self,
        path: &Path,
        diagnostic: &Highlighting<Diagnostic>,
    ) -> Option<impl Future<Output = Vec<Action>> + Send + use<>> {
        self.action_kinds()?.is_none_or(|kinds| kinds.iter().any(is_quick_fix)).then_some(())?;
        let range = lsp_range(&self.text(path)?, &diagnostic.range);
        let ask = |range: lsp_types::Range| {
            let context = CodeActionContext {
                diagnostics: vec![Diagnostic { range, ..diagnostic.info.clone() }],
                only: Some(vec![CodeActionKind::QUICKFIX]),
                trigger_kind: Some(CodeActionTriggerKind::AUTOMATIC),
            };
            self.code_actions(path, range, context)
        };
        let found = ask(range)?;
        // rust-analyzer looks for the check's own suggestions where the problem was in the saved text.
        let place = diagnostic.info.range;
        let suggested = (diagnostic.is_of_saved_text && place != range).then(|| ask(place)).flatten();
        let (client, is_of_saved_text, problem) = (self.clone(), diagnostic.is_of_saved_text, diagnostic.info.clone());
        Some(async move {
            let mut found = found.await;
            if let Some(suggested) = suggested {
                found.retain(|action| !client.is_for_saved_text(action));
                found.extend(suggested.await.into_iter().filter(|action| client.is_for_saved_text(action)));
            }
            let current = |action| match action {
                // One at another problem's place in the saved text.
                action if client.is_for_saved_text(&action) && !is_of_saved_text => None,
                CodeActionOrCommand::CodeAction(action) if client.is_for_saved_text(&action.clone().into()) => {
                    Some(client.for_current_text(action)?.into())
                }
                action => Some(action),
            };
            let mut offered = offered(found.into_iter().filter_map(current).collect(), |_| true, MAX_QUICK_FIXES);
            offered.iter_mut().for_each(|action| action.solves = is_of_saved_text.then(|| problem.clone()));
            offered
        })
    }

    /// Whether an action is a suggestion of a check of the saved files, which the server hands on as it
    /// is: with an edit for that text, so without a version.
    fn is_for_saved_text(&self, action: &CodeActionOrCommand) -> bool {
        let CodeActionOrCommand::CodeAction(CodeAction { edit: Some(edit), .. }) = action else { return false };
        let Ok(changes) = file_changes(edit.clone()) else { return false };
        !self.saved_text_sources().is_empty() && changes.iter().any(|change| matches!(change, FileChange::Edit { version: None, .. }))
    }

    /// Moves such a suggestion to where its text is now, unless that has changed.
    fn for_current_text(&self, action: CodeAction) -> Option<CodeAction> {
        let changes = file_changes(action.edit?).ok()?.into_iter().map(|change| match change {
            FileChange::Edit { path, version: None, edits } => {
                let uri = path_to_uri(&path).ok()?;
                // One that isn't open has its saved text.
                let (version, edits) = match self.with_document(&path, |document| (document.version, document.current_edits(&edits))) {
                    Some((version, edits)) => (Some(version), edits?),
                    None => (None, edits),
                };
                let text_document = OptionalVersionedTextDocumentIdentifier { uri, version };
                Some(TextDocumentEdit { text_document, edits: edits.into_iter().map(OneOf::Left).collect() })
            }
            _ => None,
        });
        let document_changes = Some(DocumentChanges::Edits(changes.collect::<Option<_>>()?));
        Some(CodeAction { edit: Some(WorkspaceEdit { document_changes, ..WorkspaceEdit::default() }), ..action })
    }

    /// Asks for what else can be done with the characters `range` of an open file.
    pub fn intentions(&self, path: &Path, range: Range<usize>) -> Option<impl Future<Output = Vec<Action>> + Send + use<>> {
        self.action_kinds()?.is_none_or(|kinds| kinds.iter().any(|kind| !is_quick_fix(kind))).then_some(())?;
        let text = self.text(path)?;
        let context = CodeActionContext { trigger_kind: Some(CodeActionTriggerKind::AUTOMATIC), ..CodeActionContext::default() };
        let found = self.code_actions(path, lsp_range(&text, &range), context)?;
        // Quick fixes come with their problems.
        Some(async move { offered(found.await, |action| !action.kind.as_ref().is_some_and(is_quick_fix), MAX_INTENTIONS) })
    }

    fn code_actions(
        &self,
        path: &Path,
        range: lsp_types::Range,
        context: CodeActionContext,
    ) -> Option<impl Future<Output = CodeActionResponse> + Send + use<>> {
        let response = self.request::<request::CodeActionRequest>(CodeActionParams {
            text_document: TextDocumentIdentifier::new(path_to_uri(path).ok()?),
            range,
            context,
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        });
        Some(async move { response.await.inspect_err(|error| log::debug!("codeAction: {error}")).ok().flatten().unwrap_or_default() })
    }

    /// The changes that `action` makes, then the command to run, if any (`resolveCodeAction`).
    pub fn resolve_action(
        &self,
        action: Action,
    ) -> impl Future<Output = Result<(Vec<FileChange>, Option<Command>), String>> + Send + use<> {
        let resolves = matches!(
            self.capabilities().code_action_provider,
            Some(CodeActionProviderCapability::Options(CodeActionOptions { resolve_provider: Some(true), .. }))
        );
        // One with an edit, or a command alone, is complete.
        let asked =
            (resolves && action.action.edit.is_none()).then(|| self.request::<request::CodeActionResolveRequest>(action.action.clone()));
        let client = self.clone();
        async move {
            let action = match asked {
                Some(asked) => asked.await.map_err(|error| error.to_string())?,
                None => action.action,
            };
            let changes = action.edit.map(file_changes).transpose()?.unwrap_or_default();
            let (known, unknown) = match action.command {
                Some(command) if client.can_execute(&command.command) => (Some(command), None),
                command => (None, command),
            };
            if changes.is_empty() && known.is_none() {
                return Err(unknown.map_or("the server gave no changes".into(), |command| format!("unknown command {}", command.command)));
            }
            let command = known;
            Ok((changes, command))
        }
    }

    /// What `action` would make of the text of an open file; none if it doesn't change it
    /// (`LspIntentionAction.generatePreview`, which leaves out what it does to other files).
    pub fn changed_text(&self, action: Action, path: &Path) -> impl Future<Output = Option<String>> + Send + use<> {
        let (text, path) = (self.text(path), path.to_owned());
        let resolved = self.resolve_action(action);
        async move {
            let text = text?;
            let of_file = |change| match change {
                FileChange::Edit { path: changed, edits, .. } if changed == path => edits,
                _ => Vec::new(),
            };
            let edits: Vec<_> = resolved.await.ok()?.0.into_iter().flat_map(of_file).collect();
            let edits = text_edits(&text, &edits).filter(|edits| !edits.is_empty())?;
            Some(edited(&text, &edits))
        }
    }

    /// Whether the server runs this command. Others are for editors made for that server.
    fn can_execute(&self, command: &str) -> bool {
        self.capabilities().execute_command_provider.is_some_and(|provider| provider.commands.iter().any(|known| known == command))
    }

    /// Lets the server run one of its commands, which may ask to change files meanwhile
    /// ([`crate::Event::ApplyEdit`]).
    pub fn execute_command(&self, command: Command) -> impl Future<Output = Result<(), Failure>> + Send + use<> {
        let response = self.request::<request::ExecuteCommand>(ExecuteCommandParams {
            command: command.command,
            arguments: command.arguments.unwrap_or_default(),
            work_done_progress_params: WorkDoneProgressParams::default(),
        });
        async move { response.await.map(drop) }
    }
}

fn is_quick_fix(kind: &CodeActionKind) -> bool {
    kind.as_str().starts_with(CodeActionKind::QUICKFIX.as_str())
}

fn lsp_range(text: &Rope, range: &Range<usize>) -> lsp_types::Range {
    lsp_types::Range::new(to_position(text, range.start), to_position(text, range.end))
}

/// The enabled ones that `wanted` takes, preferred ones first (`isEnabledAndPreferred`).
fn offered(found: CodeActionResponse, wanted: impl Fn(&CodeAction) -> bool, most: usize) -> Vec<Action> {
    let action = |found| match found {
        CodeActionOrCommand::CodeAction(action) => action,
        // `toCodeAction`: its edit, though empty, says that it is complete.
        CodeActionOrCommand::Command(command) => CodeAction {
            title: command.title.clone(),
            command: Some(command),
            edit: Some(WorkspaceEdit::default()),
            ..CodeAction::default()
        },
    };
    let mut actions: Vec<_> = found.into_iter().map(action).filter(|action| action.disabled.is_none() && wanted(action)).collect();
    actions.sort_by_key(|action| action.is_preferred != Some(true));
    // rust-analyzer has titles with code of several lines.
    let title = |action: &CodeAction| action.title.split_whitespace().collect::<Vec<_>>().join(" ");
    actions.into_iter().map(|action| Action { title: title(&action), action, solves: None }).take(most).collect()
}

/// The changes of a server's edit, or why they can't be made.
pub fn file_changes(edit: WorkspaceEdit) -> Result<Vec<FileChange>, String> {
    let path = |uri: &Uri| uri_to_path(uri).ok_or_else(|| format!("{} is no file", uri.as_str()));
    let of_document = |edit: TextDocumentEdit| -> Result<FileChange, String> {
        let edits = edit.edits.into_iter().map(|edit| match edit {
            OneOf::Left(edit) => edit,
            OneOf::Right(annotated) => annotated.text_edit,
        });
        Ok(FileChange::Edit { path: path(&edit.text_document.uri)?, version: edit.text_document.version, edits: edits.collect() })
    };
    let changes = edit.changes.unwrap_or_default();
    let document_changes: Vec<_> = match edit.document_changes {
        None => Vec::new(),
        Some(DocumentChanges::Edits(edits)) => edits.into_iter().map(DocumentChangeOperation::Edit).collect(),
        Some(DocumentChanges::Operations(operations)) => operations,
    };
    if !changes.is_empty() && !document_changes.is_empty() {
        return Err("the changes are given twice".into());
    }
    let mut found = Vec::new();
    for (uri, edits) in changes {
        found.push(FileChange::Edit { path: path(&uri)?, version: None, edits });
    }
    for change in document_changes {
        found.push(match change {
            DocumentChangeOperation::Edit(edit) => of_document(edit)?,
            DocumentChangeOperation::Op(ResourceOp::Create(file)) => FileChange::Create(path(&file.uri)?),
            DocumentChangeOperation::Op(_) => return Err("renaming and deleting files is not supported".into()),
        });
    }
    Ok(found)
}

/// Edits as character ranges of `text` with what replaces them, in order; none if one is outside the
/// text or they overlap. Each range is of the text before all of them.
pub fn text_edits(text: &Rope, edits: &[TextEdit]) -> Option<Vec<(Range<usize>, String)>> {
    let mut found: Vec<_> =
        edits.iter().map(|edit| Some((to_range(text, edit.range)?, edit.new_text.replace("\r\n", "\n")))).collect::<Option<_>>()?;
    // Insertions at one place stay in the server's order, before what is replaced there.
    found.sort_by_key(|(range, _)| (range.start, range.end));
    found.is_sorted_by(|(first, _), (second, _)| first.end <= second.start).then_some(found)
}

/// `text` after `edits`, which are in order.
fn edited(text: &Rope, edits: &[(Range<usize>, String)]) -> String {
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
    use serde_json::json;

    fn edit(start: (u32, u32), end: (u32, u32), text: &str) -> TextEdit {
        TextEdit::new(lsp_types::Range::new(Position::new(start.0, start.1), Position::new(end.0, end.1)), text.into())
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
    fn preferred_actions_are_first_and_disabled_ones_left_out() {
        let found = json!([
            {"title": "a\n  b", "kind": "quickfix"},
            {"title": "off", "disabled": {"reason": "no"}},
            {"title": "run", "command": "server.run"},
            {"title": "best", "isPreferred": true, "kind": "refactor"},
        ]);
        let titles = |found: &[Action]| found.iter().map(|action| action.title.clone()).collect::<Vec<_>>();
        let found: CodeActionResponse = serde_json::from_value(found).unwrap();
        assert_eq!(titles(&offered(found.clone(), |_| true, 8)), ["best", "a b", "run"]);
        assert_eq!(titles(&offered(found, |action| !action.kind.as_ref().is_some_and(is_quick_fix), 1)), ["best"]);
    }

    #[test]
    fn changes_of_files() {
        let range = json!({"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}});
        let edits = json!([{"range": range, "newText": "a"}]);
        let changes = |edit| file_changes(serde_json::from_value(edit).unwrap());
        let made = changes(json!({"documentChanges": [
            {"kind": "create", "uri": "file:///p/a.rs"},
            {"textDocument": {"uri": "file:///p/a.rs", "version": 3}, "edits": edits},
        ]}));
        let path = PathBuf::from("/p/a.rs");
        let edited = |version| FileChange::Edit { path: path.clone(), version, edits: vec![edit((0, 0), (0, 0), "a")] };
        assert_eq!(made.unwrap(), [FileChange::Create(path.clone()), edited(Some(3))]);
        assert_eq!(changes(json!({"changes": {"file:///p/a.rs": edits}})).unwrap(), [edited(None)]);
        assert!(changes(json!({"changes": {"untitled:a": edits}})).is_err());
        assert!(changes(json!({"documentChanges": [{"kind": "delete", "uri": "file:///p/a.rs"}]})).is_err());
    }
}
