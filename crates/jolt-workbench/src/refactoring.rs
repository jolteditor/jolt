// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/features/formatter/LspFormattingService.kt
// - platform/lsp-impl/src/impl/features/formatter/LspImportOptimizer.kt
// - platform/lsp-impl/src/impl/features/formatter/LspOnTypeFormatting.kt
// - platform/lsp-impl/src/impl/features/rename/LspRenameHandler.kt
// - platform/lsp-impl/src/impl/features/codeActions/LspRefactoringCodeActions.kt
// - platform/lsp-impl/src/impl/features/extract/LspExtractRefactoringHandler.kt
// - platform/lsp-impl/src/impl/features/extract/LspRefactoringSupportProvider.kt
// - platform/lsp-impl/src/impl/features/inline/LspInlineActionHandler.kt
// - platform/lang-impl/src/com/intellij/codeInsight/actions/OptimizeImportsAction.java
// - platform/lang-impl/src/com/intellij/codeInsight/actions/ReformatCodeAction.java

//! Reformat Code, Optimize Imports and Rename in an editor, through the file's language servers, of which the first
//! that can does it; and Extract and Inline, by the actions that all of them have.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use futures::future::Either;
use gpui::{App, AppContext as _, Context, Entity, Task, WeakEntity, Window};
use jolt_editor::{Editor, RefactoringProvider};
use jolt_lsp::{Action, Client, FileChange};
use jolt_ui::list_popup::{ListEntry, ListItem, ListStyle};
use jolt_ui::popup_menu::ContextMenu;

use crate::editor_area::EditorArea;
use crate::language_servers::LanguageServers;

/// How long typing a name waits to hear where else the name is in the file.
const OTHERS_DELAY: Duration = Duration::from_millis(500);

const CHANGED: &str = "The text has changed meanwhile";

/// What Extract and Inline do and say.
pub(crate) struct ByActions {
    /// The kinds of actions, the later ones only if there are none of those before.
    pub kinds: &'static [&'static [&'static str]],
    progress: &'static str,
    none: &'static str,
    title: &'static str,
}

/// `LspRefactoringSupportProvider` and `LspInlineActionHandler`, with LspBundle's `lsp.extract` and `lsp.inline`.
pub(crate) fn by_actions(action: &str) -> Option<ByActions> {
    let kinds: &[&[&str]] = match action {
        // gopls has its own kinds for all of an expression's places and for methods, which IntelliJ doesn't ask for.
        "IntroduceVariable" => &[
            &["refactor.extract.variable", "refactor.extract.variable-all"],
            &["refactor.extract.constant", "refactor.extract.constant-all"],
        ],
        "IntroduceConstant" => &[&["refactor.extract.constant", "refactor.extract.constant-all"]],
        "IntroduceField" => &[&["refactor.extract.field"], &["refactor.extract.constant"]],
        "ExtractMethod" => &[&["refactor.extract.function", "refactor.extract.method"]],
        "Inline" => {
            return Some(ByActions {
                kinds: &[&["refactor.inline"]],
                progress: "Inlining\u{2026}",
                none: "No inline action is available here",
                title: "Inline",
            });
        }
        _ => return None,
    };
    Some(ByActions { kinds, progress: "Extracting\u{2026}", none: "No extract action is available here", title: "Extract" })
}

/// The refactorings of a file's editors.
pub(crate) struct Refactorer {
    pub servers: WeakEntity<LanguageServers>,
    pub path: PathBuf,
}

impl Refactorer {
    /// The first server that can do it, with its run.
    fn client(&self, can: impl Fn(&Client) -> bool, cx: &App) -> Option<(usize, Client)> {
        let servers = self.servers.upgrade()?;
        servers.read(cx).runs_of(&self.path).find(|(_, client)| can(client)).map(|(run, client)| (run, client.clone()))
    }

    fn wait_for<T: 'static>(&self, title: &str, answer: impl Future<Output = T> + 'static, cx: &mut App) -> Option<Task<Option<T>>> {
        self.servers.update(cx, |servers, cx| servers.wait_for(title, answer, cx)).ok()
    }

    fn reformat(&self, editor: Entity<Editor>, window: &mut Window, cx: &mut App) {
        let (document, selection) = {
            let editor = editor.read(cx);
            let (start, end) = editor.selected_range();
            (editor.document().clone(), (start != end).then_some(start..end))
        };
        let is_part = selection.is_some();
        let can = |client: &Client| if is_part { client.formats_ranges() } else { client.formats() };
        let Some((run, client)) = self.client(can, cx) else {
            // Nothing happens in IntelliJ, which leaves one wondering.
            return editor.update(cx, |editor, cx| editor.information_hint("The language server cannot reformat a selection", cx));
        };
        let Some(asked) = client.format(&self.path, selection, document.indent_style()) else { return };
        let (servers, path, version) = (self.servers.clone(), self.path.clone(), client.version(&self.path));
        let Some(asked) = self.wait_for("Reformatting code\u{2026}", asked, cx) else { return };
        window
            .spawn(cx, async move |cx| {
                let Some(edits) = asked.await else { return };
                let edits = edits.map_err(jolt_lsp::message);
                let edits = edits.map(|edits| if edits.is_empty() { vec![] } else { vec![FileChange::Edit { path, version, edits }] });
                cx.update(|window, cx| apply(&servers, run, "Reformat Code", false, edits, &editor, window, cx)).ok();
            })
            .detach();
    }

    fn optimize_imports(&self, editor: Entity<Editor>, window: &mut Window, cx: &mut App) {
        let Some((run, client)) = self.client(Client::organizes_imports, cx) else { return };
        let Some(asked) = client.organize_imports(&self.path) else { return };
        let answer = {
            let client = client.clone();
            async move {
                match asked.await {
                    Some(action) => client.resolve_action(action).await,
                    None => Ok((Vec::new(), None)),
                }
            }
        };
        let (servers, path, version) = (self.servers.clone(), self.path.clone(), client.version(&self.path));
        let title = code_insight_message("process.optimize.imports", cx);
        let Some(asked) = self.wait_for(&format!("{title}\u{2026}"), answer, cx) else { return };
        window
            .spawn(cx, async move |cx| {
                let Some(answer) = asked.await else { return };
                cx.update(|window, cx| {
                    let answer = if client.version(&path) == version { answer } else { Err(CHANGED.into()) };
                    let (changes, command) = match answer {
                        Ok((changes, command)) => (Ok(changes), command),
                        Err(error) => (Err(error), None),
                    };
                    let is_done = changes.is_ok();
                    let is_nothing = |change: &FileChange| matches!(change, FileChange::Edit { edits, .. } if edits.is_empty());
                    let is_same = command.is_none() && changes.as_ref().is_ok_and(|changes| changes.iter().all(is_nothing));
                    let changes = changes.map(|changes| if is_same { Vec::new() } else { changes });
                    apply(&servers, run, &title, false, changes, &editor, window, cx);
                    if let Some(command) = command {
                        // What it changes comes as an event.
                        let ran = client.execute_command(command);
                        cx.background_spawn(async move {
                            if let Err(error) = ran.await {
                                log::warn!("{client}: organizing imports failed: {error}");
                            }
                        })
                        .detach();
                    }
                    if is_done {
                        let hint = if is_same { "hint.text.no.unused.imports.found" } else { "hint.text.imports.optimized" };
                        let hint = code_insight_message(hint, cx);
                        editor.update(cx, |editor, cx| editor.information_hint(hint, cx));
                    }
                })
                .ok();
            })
            .detach();
    }

    /// Does what the servers offer of an action's kinds, asking which if it is several things (`requestAndApplyCodeActions`).
    fn refactor_by_actions(&self, by: ByActions, editor: Entity<Editor>, window: &mut Window, cx: &mut App) {
        let state = |editor: &Editor| (editor.document().clone(), editor.selected_range(), editor.caret_offset());
        let before = state(editor.read(cx));
        let clients: Vec<(usize, Client)> = match self.servers.upgrade() {
            Some(servers) => servers.read(cx).runs_of(&self.path).map(|(run, client)| (run, client.clone())).collect(),
            None => return,
        };
        let version = clients.iter().find_map(|(_, client)| client.version(&self.path));
        let (start, end) = before.1;
        let path = self.path.clone();
        let answer = async move {
            let (mut disabled, mut failure) = (None, None);
            for kinds in by.kinds {
                let asked = clients.iter().filter_map(|(run, client)| Some((*run, client.actions_of(&path, start..end, kinds)?)));
                let mut found: Vec<(usize, Action)> = Vec::new();
                for (run, asked) in asked.collect::<Vec<_>>() {
                    match asked.await {
                        Ok(of_kind) => {
                            disabled = disabled.or(of_kind.disabled);
                            found.extend(of_kind.actions.into_iter().map(|action| (run, action)));
                        }
                        Err(error) => failure = failure.or(Some(jolt_lsp::message(error))),
                    }
                }
                if !found.is_empty() {
                    found.sort_by_key(|(_, action)| !action.is_preferred());
                    return Ok(found);
                }
            }
            Err(disabled.or(failure).unwrap_or_else(|| by.none.to_owned()))
        };
        let Some(asked) = self.wait_for(by.progress, answer, cx) else { return };
        let (servers, path) = (self.servers.clone(), self.path.clone());
        window
            .spawn(cx, async move |cx| {
                let Some(found) = asked.await else { return };
                cx.update(|window, cx| {
                    let now = state(editor.read(cx));
                    // The user has gone on meanwhile, which IntelliJ's modal progress prevents.
                    if !Arc::ptr_eq(&now.0, &before.0) || (now.1, now.2) != (before.1, before.2) {
                        return;
                    }
                    let mut found = match found {
                        Ok(found) => found,
                        Err(error) => return editor.update(cx, |editor, cx| editor.error_hint(error, cx)),
                    };
                    let run = move |(run, action): (usize, Action), window: &mut Window, cx: &mut App| {
                        servers.update(cx, |servers, cx| servers.run_action(run, action, &path, version, window, cx)).ok();
                    };
                    if found.len() == 1 {
                        return run(found.remove(0), window, cx);
                    }
                    choose_action(by.title, found, &editor, run, window, cx);
                })
                .ok();
            })
            .detach();
    }

    fn start_renaming(&self, editor: Entity<Editor>, window: &mut Window, cx: &mut App) {
        let Some((_, client)) = self.client(Client::renames, cx) else { return };
        let state = |editor: &Editor| (editor.document().clone(), editor.caret_offset());
        let before = state(editor.read(cx));
        let offset = before.1;
        let Some(prepared) = client.prepare_rename(&self.path, offset) else { return };
        let others = client.occurrences(&self.path, offset);
        // LspBundle `lsp.rename.prepare.progress.title`.
        let Some(prepared) = self.wait_for("Preparing Rename\u{2026}", prepared, cx) else { return };
        window
            .spawn(cx, async move |cx| {
                let Some(prepared) = prepared.await else { return };
                let others = match others {
                    Some(others) if matches!(prepared, Ok(Some(_))) => {
                        let enough = cx.background_executor().timer(OTHERS_DELAY);
                        match futures::future::select(Box::pin(others), Box::pin(enough)).await {
                            Either::Left((others, _)) => others,
                            Either::Right(_) => Vec::new(),
                        }
                    }
                    _ => Vec::new(),
                };
                editor.update(cx, |editor, cx| {
                    let now = state(editor);
                    // The user has gone on meanwhile, which IntelliJ's modal progress prevents.
                    if !Arc::ptr_eq(&now.0, &before.0) || now.1 != before.1 {
                        return;
                    }
                    match prepared {
                        Ok(Some((place, name))) => {
                            let name = name.unwrap_or_else(|| now.0.text(place.start, place.end));
                            editor.start_renaming(offset, place, name, others.into_iter().map(|(place, _)| place).collect(), cx);
                        }
                        // RefactoringBundle `cannot.perform.refactoring` and `error.wrong.caret.position.symbol.to.rename`.
                        Ok(None) => {
                            editor.error_hint("Cannot perform refactoring.\nCaret should be positioned at symbol to be renamed", cx)
                        }
                        Err(error) => editor.error_hint(jolt_lsp::message(error), cx),
                    }
                });
            })
            .detach();
    }
}

impl RefactoringProvider for Refactorer {
    fn can_do(&self, action: &str, cx: &App) -> bool {
        let by = by_actions(action);
        let can = |client: &Client| match action {
            _ if let Some(by) = &by => by.kinds.iter().copied().flatten().any(|kind| client.has_actions_of(kind)),
            "RenameElement" => client.renames(),
            "OptimizeImports" => client.organizes_imports(),
            _ => client.formats() || client.formats_ranges(),
        };
        self.client(can, cx).is_some()
    }

    fn refactor(&self, action: &'static str, editor: Entity<Editor>, window: &mut Window, cx: &mut App) {
        if let Some(by) = by_actions(action) {
            return self.refactor_by_actions(by, editor, window, cx);
        }
        match action {
            "RenameElement" => self.start_renaming(editor, window, cx),
            "OptimizeImports" => self.optimize_imports(editor, window, cx),
            _ => self.reformat(editor, window, cx),
        }
    }

    fn format_typed(&self, character: char, editor: Entity<Editor>, window: &mut Window, cx: &mut App) {
        let Some((run, client)) = self.client(|client| client.formats_after(character), cx) else { return };
        let before = editor.read(cx).document().clone();
        let (servers, path, offset) = (self.servers.clone(), self.path.clone(), editor.read(cx).caret_offset());
        // The server gets the text with the character only after this.
        window
            .spawn(cx, async move |cx| {
                let asked = client.format_after(&path, offset, character, before.indent_style());
                let version = client.version(&path);
                let Some(asked) = asked else { return };
                let edits = match asked.await {
                    Ok(edits) if !edits.is_empty() => edits,
                    Ok(_) => return,
                    Err(error) => return log::debug!("{client}: formatting while typing failed: {error}"),
                };
                cx.update(|window, cx| {
                    if !editor.read(cx).can_format_typed() || !editor.read(cx).document().same_text(&before) {
                        return;
                    }
                    let completes = editor.read(cx).awaits_suggestions();
                    // LspBundle `command.name.lsp.on.type.formatting`.
                    let changes = vec![FileChange::Edit { path, version, edits }];
                    apply(&servers, run, "On-Type Formatting", false, Ok(changes), &editor, window, cx);
                    if completes {
                        editor.update(cx, |editor, cx| editor.suggest_again(window, cx));
                    }
                })
                .ok();
            })
            .detach();
    }

    fn rename(&self, offset: usize, name: String, new_name: String, editor: Entity<Editor>, window: &mut Window, cx: &mut App) {
        let Some((run, client)) = self.client(Client::renames, cx) else { return };
        let Some(asked) = client.rename(&self.path, offset, new_name) else { return };
        let (servers, path, version) = (self.servers.clone(), self.path.clone(), client.version(&self.path));
        // LspBundle `lsp.rename.progress.title`.
        let Some(asked) = self.wait_for("Renaming\u{2026}", asked, cx) else { return };
        window
            .spawn(cx, async move |cx| {
                let Some(changes) = asked.await else { return };
                let changes = changes.map_err(jolt_lsp::message);
                let changes = if client.version(&path) == version { changes } else { Err(CHANGED.into()) };
                // RefactoringBundle `renaming.command.name`.
                let command = format!("Renaming {name}");
                cx.update(|window, cx| apply(&servers, run, &command, true, changes, &editor, window, cx)).ok();
            })
            .detach();
    }
}

/// Asks which of several actions to do, at the caret of `editor`.
fn choose_action(
    title: &'static str,
    found: Vec<(usize, Action)>,
    editor: &Entity<Editor>,
    run: impl Clone + Fn((usize, Action), &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(area) = window.root::<crate::workbench::Workbench>().flatten().map(|workbench| workbench.read(cx).editors.clone()) else {
        return;
    };
    let entries =
        found.iter().enumerate().map(|(index, (_, action))| ListEntry::Item(ListItem::new(index.to_string(), action.title.clone())));
    let entries = entries.collect();
    let (position, line_top) = (editor.read(cx).popup_position(cx), editor.read(cx).popup_line_top(cx));
    let style = ListStyle { chooser: true, own_icon_room: true, above: Some(line_top.into()), ..ListStyle::default() };
    area.update(cx, |area, cx| {
        let choose = move |_: &mut EditorArea, id: gpui::SharedString, window: &mut Window, cx: &mut Context<EditorArea>| {
            if let Some(chosen) = id.parse::<usize>().ok().and_then(|index| found.get(index)).cloned() {
                let run = run.clone();
                // It changes the area.
                window.defer(cx, move |window, cx| run(chosen, window, cx));
            }
        };
        ContextMenu::show_list_with(area, |area| &mut area.context_menu, Some(title.into()), entries, position, style, choose, window, cx);
    });
}

/// A message of CodeInsightBundle.
fn code_insight_message(key: &str, cx: &App) -> String {
    jolt_ui::popup_menu::ActionTexts::message("messages.CodeInsightBundle", key, &[], cx).unwrap_or_default().to_string()
}

/// Makes the changes of an answer, or shows what went wrong (`showErrorHint`).
#[allow(clippy::too_many_arguments)]
fn apply(
    servers: &WeakEntity<LanguageServers>,
    run: usize,
    command: &str,
    asks: bool,
    changes: Result<Vec<FileChange>, String>,
    editor: &Entity<Editor>,
    window: &mut Window,
    cx: &mut App,
) {
    let make = |changes: Vec<FileChange>, window: &mut Window, cx: &mut App| {
        if changes.is_empty() {
            return Ok(());
        }
        let made = servers.update(cx, |servers: &mut LanguageServers, cx: &mut Context<LanguageServers>| {
            servers.make_changes(run, command, asks, changes, window, cx)
        });
        made.unwrap_or(Ok(()))
    };
    if let Err(error) = changes.and_then(|changes| make(changes, window, cx)) {
        editor.update(cx, |editor, cx| editor.error_hint(error, cx));
    }
}
