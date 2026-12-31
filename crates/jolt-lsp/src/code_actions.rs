// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/features/quickFix/LspQuickFixSet.kt
// - platform/lsp-impl/src/impl/features/intention/LspIntentionActionService.kt
// - platform/lsp-impl/src/impl/features/codeActions/LspRefactoringCodeActions.kt
// - platform/lsp-impl/src/impl/LspServerCapabilities.kt
// - platform/lsp-impl/src/impl/features/LspExecuteCommand.kt
// - platform/lsp-impl/src/impl/features/formatter/LspImportOptimizer.kt
// - platform/lsp/src/api/customization/LspIntentionAction.kt

//! What a server offers to do at a place: fixes for its diagnostics and other actions
//! (`textDocument/codeAction`), and the edits they make.

use std::ops::Range;

use jolt_util::machine_path::{Machine, MachinePath};
use lsp_types::*;
use ropey::Rope;
use serde_json::Value;

use crate::client::{Client, Failure};
use crate::documents::Highlighting;
use crate::workspace_edit::{FileChange, FileEdit, edited, file_changes, placed_edits};
use crate::{path_to_uri, to_position};

/// `LspQuickFixSet.MAX_QUICK_FIXES`.
const MAX_QUICK_FIXES: usize = 8;
/// The `LspIntentionActionWrapper`s registered.
const MAX_INTENTIONS: usize = 15;

/// What a server does to a whole file, without being told a place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceAction {
    OrganizeImports,
    /// Makes the fixes that are safe to make without a look at them.
    FixAll,
}

impl SourceAction {
    fn kind(self) -> CodeActionKind {
        match self {
            Self::OrganizeImports => CodeActionKind::SOURCE_ORGANIZE_IMPORTS,
            Self::FixAll => CodeActionKind::SOURCE_FIX_ALL,
        }
    }
}

/// Something a server can do.
#[derive(Debug, Clone, PartialEq)]
pub struct Action {
    pub title: String,
    /// Without its edit, which is in `changes`.
    action: CodeAction,
    changes: Option<Result<Vec<FileChange>, String>>,
    /// What it fixes, if that is a problem that a check of the saved files found.
    pub solves: Option<Diagnostic>,
}

impl Action {
    /// Whether it takes code out to a place of its own, which then wants a name.
    pub fn is_extraction(&self) -> bool {
        self.action.kind.as_ref().is_some_and(|kind| is_within(kind.as_str(), CodeActionKind::REFACTOR_EXTRACT.as_str()))
    }

    pub fn is_preferred(&self) -> bool {
        self.action.is_preferred == Some(true)
    }
}

/// What a server can do of some kinds.
#[derive(Debug, Default)]
pub struct ActionsOfKind {
    pub actions: Vec<Action>,
    /// Why it can't do one of them here.
    pub disabled: Option<String>,
}

/// `textDocument/codeAction`, answered with the actions as they are.
enum AskActions {}

impl request::Request for AskActions {
    type Params = CodeActionParams;
    type Result = Option<Vec<Value>>;
    const METHOD: &'static str = request::CodeActionRequest::METHOD;
}

/// `codeAction/resolve`, in the same way.
enum ResolveAction {}

impl request::Request for ResolveAction {
    type Params = CodeAction;
    type Result = Value;
    const METHOD: &'static str = request::CodeActionResolveRequest::METHOD;
}

/// An action as a server gives it, its edit read apart.
struct Found {
    action: CodeActionOrCommand,
    changes: Option<Result<Vec<FileChange>, String>>,
}

impl Found {
    fn read(mut value: Value, machine: &Machine) -> Result<Self, String> {
        let edit = value.as_object_mut().and_then(|action| action.remove("edit")).filter(|edit| !edit.is_null());
        let action = serde_json::from_value(value).map_err(|error| error.to_string())?;
        Ok(Self { action, changes: edit.map(|edit| file_changes(edit, machine)) })
    }

    fn changes(&self) -> &[FileChange] {
        self.changes.as_ref().and_then(|changes| changes.as_ref().ok()).map_or(&[], Vec::as_slice)
    }
}

impl Client {
    fn action_kinds(&self) -> Option<Option<Vec<CodeActionKind>>> {
        match self.capabilities().code_action_provider? {
            CodeActionProviderCapability::Simple(supported) => supported.then_some(None),
            CodeActionProviderCapability::Options(options) => Some(options.code_action_kinds),
        }
    }

    /// What to ask for to get actions of `kind`: it, or the wider kind that the server gives them; none if
    /// it has none (`supportsCodeActionsOfKind`).
    fn asked_kind(&self, kind: &str) -> Option<CodeActionKind> {
        let Some(known) = self.action_kinds()? else { return Some(kind.to_owned().into()) };
        let known = || known.iter().map(CodeActionKind::as_str);
        if known().any(|known| is_within(known, kind)) {
            return Some(kind.to_owned().into());
        }
        let wider = known().filter(|known| is_within(kind, known)).max_by_key(|known| known.len())?.to_owned();
        let told_apart = &self.config().action_kinds;
        // It has none of this kind if others of the wider kind are told apart.
        if told_apart.iter().any(|(_, told)| is_within(told, &wider)) {
            return told_apart.iter().any(|(_, told)| is_within(told, kind)).then(|| wider.into());
        }
        Some(kind.to_owned().into())
    }

    /// Whether the server may have actions of this kind.
    pub fn has_actions_of(&self, kind: &str) -> bool {
        self.asked_kind(kind).is_some()
    }

    /// Whether an action is of this kind, as far as the server tells.
    pub fn is_of_kind(&self, action: &Action, kind: &str) -> bool {
        kind_of(&action.action, &self.config().action_kinds).is_some_and(|own| is_within(own, kind))
    }

    /// Asks for what can be done of `kinds` with the characters `range` of an open file (`requestCodeActions`).
    pub fn actions_of(
        &self,
        path: &MachinePath,
        range: Range<usize>,
        kinds: &'static [&'static str],
    ) -> Option<impl Future<Output = Result<ActionsOfKind, Failure>> + Send + use<>> {
        let mut only: Vec<_> = kinds.iter().filter_map(|kind| self.asked_kind(kind)).collect();
        only.dedup();
        if only.is_empty() {
            return None;
        }
        let context = CodeActionContext { diagnostics: Vec::new(), only: Some(only), trigger_kind: Some(CodeActionTriggerKind::INVOKED) };
        let found = self.asked_actions(path, lsp_range(&self.text(path)?, &range), context)?;
        let told_apart = self.config().action_kinds.clone();
        Some(async move {
            let found = found.await?;
            // One without a kind is trusted to be what was asked for.
            let is_wanted = |action: &CodeAction| {
                let kind = kind_of(action, &told_apart);
                kind.is_none_or(|kind| kinds.iter().any(|wanted| is_within(kind, wanted)))
            };
            let reason = |found: &Found| match &found.action {
                CodeActionOrCommand::CodeAction(action) if is_wanted(action) => {
                    action.disabled.as_ref().map(|disabled| disabled.reason.clone())
                }
                _ => None,
            };
            let disabled = found.iter().filter_map(reason).find(|reason| !reason.trim().is_empty());
            Ok(ActionsOfKind { actions: offered(found, is_wanted, usize::MAX), disabled })
        })
    }

    /// Asks for the fixes of a problem in an open file, if the server has any to give.
    pub fn quick_fixes(
        &self,
        path: &MachinePath,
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
            let current = |found: Found| match client.is_for_saved_text(&found) {
                // One at another problem's place in the saved text.
                true if !is_of_saved_text => None,
                true => client.for_current_text(found),
                false => Some(found),
            };
            let mut offered = offered(found.into_iter().filter_map(current).collect(), |_| true, MAX_QUICK_FIXES);
            offered.iter_mut().for_each(|action| action.solves = is_of_saved_text.then(|| problem.clone()));
            offered
        })
    }

    /// Whether an action is a suggestion of a check of the saved files, which the server hands on as it
    /// is: with an edit for that text, so without a version.
    fn is_for_saved_text(&self, found: &Found) -> bool {
        !self.saved_text_sources().is_empty()
            && found.changes().iter().any(|change| matches!(change, FileChange::Edit { version: None, .. }))
    }

    /// Moves such a suggestion to where its text is now, unless that has changed.
    fn for_current_text(&self, found: Found) -> Option<Found> {
        let changes = found.changes().iter().map(|change| match change {
            FileChange::Edit { path, version: None, edits } => {
                let current = self.with_document(path, |document| {
                    let edit = |edit: &FileEdit| Some(FileEdit { range: document.current_range(edit.range)?, ..edit.clone() });
                    (document.version, edits.iter().map(edit).collect::<Option<Vec<_>>>())
                });
                // One that isn't open has its saved text.
                let (version, edits) = match current {
                    Some((version, edits)) => (Some(version), edits?),
                    None => (None, edits.clone()),
                };
                Some(FileChange::Edit { path: path.clone(), version, edits })
            }
            _ => None,
        });
        let changes = Some(Ok(changes.collect::<Option<_>>()?));
        Some(Found { changes, ..found })
    }

    /// Asks for what else can be done with the characters `range` of an open file.
    pub fn intentions(&self, path: &MachinePath, range: Range<usize>) -> Option<impl Future<Output = Vec<Action>> + Send + use<>> {
        self.action_kinds()?.is_none_or(|kinds| kinds.iter().any(|kind| !is_quick_fix(kind))).then_some(())?;
        let text = self.text(path)?;
        let context = CodeActionContext { trigger_kind: Some(CodeActionTriggerKind::AUTOMATIC), ..CodeActionContext::default() };
        let found = self.code_actions(path, lsp_range(&text, &range), context)?;
        // Quick fixes come with their problems.
        Some(async move { offered(found.await, |action| !action.kind.as_ref().is_some_and(is_quick_fix), MAX_INTENTIONS) })
    }

    /// Whether the server says that it does this (`supportsExplicitlyCodeActionOfKind`).
    pub fn has_source_action(&self, action: SourceAction) -> bool {
        let wanted = action.kind();
        self.action_kinds().flatten().is_some_and(|kinds| kinds.iter().any(|kind| is_within(kind.as_str(), wanted.as_str())))
    }

    /// Asks how to do this to an open file; none if it needs nothing.
    fn source_action(&self, path: &MachinePath, action: SourceAction) -> Option<impl Future<Output = Option<Action>> + Send + use<>> {
        self.has_source_action(action).then_some(())?;
        let context = CodeActionContext {
            diagnostics: Vec::new(),
            only: Some(vec![action.kind()]),
            trigger_kind: Some(CodeActionTriggerKind::INVOKED),
        };
        // The range doesn't matter.
        let found = self.code_actions(path, lsp_types::Range::default(), context)?;
        // As in IntelliJ, several to choose from count as none.
        Some(async move {
            let mut found = offered(found.await, |_| true, 2);
            if found.len() == 1 { found.pop() } else { None }
        })
    }

    fn code_actions(
        &self,
        path: &MachinePath,
        range: lsp_types::Range,
        context: CodeActionContext,
    ) -> Option<impl Future<Output = Vec<Found>> + Send + use<>> {
        let found = self.asked_actions(path, range, context)?;
        Some(async move { found.await.inspect_err(|error| log::debug!("codeAction: {error}")).unwrap_or_default() })
    }

    fn asked_actions(
        &self,
        path: &MachinePath,
        range: lsp_types::Range,
        context: CodeActionContext,
    ) -> Option<impl Future<Output = Result<Vec<Found>, Failure>> + Send + use<>> {
        let response = self.request::<AskActions>(CodeActionParams {
            text_document: TextDocumentIdentifier::new(path_to_uri(path).ok()?),
            range,
            context,
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        });
        let machine = self.machine();
        Some(async move {
            let found = response.await?.unwrap_or_default();
            let read = |value| Found::read(value, &machine).inspect_err(|error| log::warn!("codeAction: {error}")).ok();
            Ok(found.into_iter().filter_map(read).collect())
        })
    }

    /// The changes that `action` makes, then the command to run, if any (`resolveCodeAction`).
    pub fn resolve_action(
        &self,
        action: Action,
    ) -> impl Future<Output = Result<(Vec<FileChange>, Option<Command>), String>> + Send + use<> {
        let changes = self.changes_of(action);
        async move {
            let (changes, command) = changes.await?;
            if changes.is_empty() && command.is_none() { Err("the server gave no changes".into()) } else { Ok((changes, command)) }
        }
    }

    /// Asks for the changes that doing this to an open file makes, and a command to run after them; neither if it needs nothing.
    pub fn source_changes(
        &self,
        path: &MachinePath,
        action: SourceAction,
    ) -> Option<impl Future<Output = Result<(Vec<FileChange>, Option<Command>), String>> + Send + use<>> {
        let asked = self.source_action(path, action)?;
        let client = self.clone();
        Some(async move {
            match asked.await {
                Some(action) => client.changes_of(action).await,
                None => Ok((Vec::new(), None)),
            }
        })
    }

    fn changes_of(&self, action: Action) -> impl Future<Output = Result<(Vec<FileChange>, Option<Command>), String>> + Send + use<> {
        let resolves = matches!(
            self.capabilities().code_action_provider,
            Some(CodeActionProviderCapability::Options(CodeActionOptions { resolve_provider: Some(true), .. }))
        );
        // One with an edit, or a command alone, is complete.
        let asked = (resolves && action.changes.is_none()).then(|| self.request::<ResolveAction>(action.action.clone()));
        let (client, machine) = (self.clone(), self.machine());
        async move {
            let (command, changes) = match asked {
                Some(asked) => {
                    let found = Found::read(asked.await.map_err(|error| error.to_string())?, &machine)?;
                    let command = match found.action {
                        CodeActionOrCommand::CodeAction(action) => action.command,
                        CodeActionOrCommand::Command(command) => Some(command),
                    };
                    (command, found.changes)
                }
                None => (action.action.command, action.changes),
            };
            let changes = changes.transpose()?.unwrap_or_default();
            let (known, unknown) = match command {
                Some(command) if client.can_execute(&command.command) => (Some(command), None),
                command => (None, command),
            };
            match unknown {
                Some(command) if changes.is_empty() => Err(format!("unknown command {}", command.command)),
                _ => Ok((changes, known)),
            }
        }
    }

    /// What `action` would make of the text of an open file; none if it doesn't change it
    /// (`LspIntentionAction.generatePreview`, which leaves out what it does to other files). `plain`
    /// gives a snippet's text.
    pub fn changed_text(
        &self,
        action: Action,
        path: &MachinePath,
        plain: fn(&str) -> String,
    ) -> impl Future<Output = Option<String>> + Send + use<> {
        let (text, path) = (self.text(path), path.to_owned());
        let resolved = self.resolve_action(action);
        async move {
            let text = text?;
            let of_file = |change| match change {
                FileChange::Edit { path: changed, edits, .. } if changed == path => edits,
                _ => Vec::new(),
            };
            let edits: Vec<_> = resolved.await.ok()?.0.into_iter().flat_map(of_file).collect();
            let edits = placed_edits(&text, &edits).filter(|edits| !edits.is_empty())?;
            let plain = |edit: FileEdit| if edit.is_snippet { plain(&edit.new_text) } else { edit.new_text };
            Some(edited(&text, &edits.into_iter().map(|(range, edit)| (range, plain(edit))).collect::<Vec<_>>()))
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

/// Whether `kind` is `wider` or in its subtree, by the parts between dots.
fn is_within(kind: &str, wider: &str) -> bool {
    kind.strip_prefix(wider).is_some_and(|rest| wider.is_empty() || rest.is_empty() || rest.starts_with('.'))
}

/// An action's kind, or the narrower one that its `id` tells.
fn kind_of<'a>(action: &'a CodeAction, told_apart: &'a [(String, String)]) -> Option<&'a str> {
    let id = action.data.as_ref().and_then(|data| data.get("id")?.as_str());
    let told = id.and_then(|id| told_apart.iter().find(|(start, _)| id.starts_with(start)));
    told.map(|(_, kind)| kind.as_str()).or(action.kind.as_ref().map(CodeActionKind::as_str))
}

fn is_quick_fix(kind: &CodeActionKind) -> bool {
    kind.as_str().starts_with(CodeActionKind::QUICKFIX.as_str())
}

fn lsp_range(text: &Rope, range: &Range<usize>) -> lsp_types::Range {
    lsp_types::Range::new(to_position(text, range.start), to_position(text, range.end))
}

/// The enabled ones that `wanted` takes, preferred ones first (`isEnabledAndPreferred`).
fn offered(found: Vec<Found>, wanted: impl Fn(&CodeAction) -> bool, most: usize) -> Vec<Action> {
    let action = |found: Found| match found.action {
        CodeActionOrCommand::CodeAction(action) => (action, found.changes),
        // `toCodeAction`: its edit, though empty, says that it is complete.
        CodeActionOrCommand::Command(command) => {
            (CodeAction { title: command.title.clone(), command: Some(command), ..CodeAction::default() }, Some(Ok(Vec::new())))
        }
    };
    let wanted = |(action, _): &(CodeAction, _)| action.disabled.is_none() && wanted(action);
    let mut actions: Vec<_> = found.into_iter().map(action).filter(wanted).collect();
    actions.sort_by_key(|(action, _)| action.is_preferred != Some(true));
    // rust-analyzer has titles with code of several lines.
    let title = |action: &CodeAction| action.title.split_whitespace().collect::<Vec<_>>().join(" ");
    let action = |(action, changes)| Action { title: title(&action), action, changes, solves: None };
    actions.into_iter().map(action).take(most).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn preferred_actions_are_first_and_disabled_ones_left_out() {
        let found = json!([
            {"title": "a\n  b", "kind": "quickfix"},
            {"title": "off", "disabled": {"reason": "no"}},
            {"title": "run", "command": "server.run"},
            {"title": "best", "isPreferred": true, "kind": "refactor"},
        ]);
        let titles = |found: &[Action]| found.iter().map(|action| action.title.clone()).collect::<Vec<_>>();
        let read =
            || found.as_array().unwrap().iter().map(|found| Found::read(found.clone(), &Machine::Local).unwrap()).collect::<Vec<_>>();
        assert_eq!(titles(&offered(read(), |_| true, 8)), ["best", "a b", "run"]);
        assert_eq!(titles(&offered(read(), |action| !action.kind.as_ref().is_some_and(is_quick_fix), 1)), ["best"]);
    }

    #[test]
    fn kinds_go_by_their_parts() {
        assert!(is_within("refactor.extract.variable", "refactor.extract") && is_within("refactor.inline", "refactor.inline"));
        assert!(
            is_within("quickfix", "") && !is_within("refactor.inline2", "refactor.inline") && !is_within("refactor", "refactor.inline")
        );
    }

    #[test]
    fn an_id_tells_a_narrower_kind() {
        let told_apart = [("extract_variable:".to_owned(), "refactor.extract.variable".to_owned())];
        let action =
            |id: &str| CodeAction { kind: Some(CodeActionKind::REFACTOR_EXTRACT), data: Some(json!({"id": id})), ..CodeAction::default() };
        assert_eq!(kind_of(&action("extract_variable:RefactorExtract:0:"), &told_apart), Some("refactor.extract.variable"));
        assert_eq!(kind_of(&action("extract_static:RefactorExtract:2:"), &told_apart), Some("refactor.extract"));
        assert_eq!(kind_of(&CodeAction::default(), &told_apart), None);
    }
}
