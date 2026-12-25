// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/actionsOnSave/impl/ActionsOnSaveFileDocumentManagerListener.kt
// - platform/lang-impl/src/com/intellij/codeInsight/actions/onSave/FormatOnSaveAction.kt
// - platform/lang-impl/src/com/intellij/codeInsight/actions/AbstractLayoutCodeProcessor.kt

//! What is done to files once they were saved, by their language servers; they are saved again after it.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::FutureExt as _;
use futures::future::LocalBoxFuture;
use gpui::{App, AsyncWindowContext, Context, Entity, SharedString, WeakEntity, Window};
use jolt_editor::line_status::{LineStatusRange, compute};
use jolt_editor::{Document, Editor};
use jolt_lsp::{Client, FileChange, FileEdit, SourceAction, placed_edits};
use jolt_settings::actions_on_save::{ActionsOnSave, ApplicableTypes, FileTypeChoice, TypedAction};
use jolt_ui::popup_menu::ActionTexts;

use crate::file_type;
use crate::language_servers::LanguageServers;
use crate::workbench::Workbench;

/// In the order that they are done. IntelliJ reformats first, but its other actions format what they change themselves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    OptimizeImports,
    CleanUp,
    Reformat,
}

/// Replacements of parts of a text, by characters.
type Edits = Vec<(Range<usize>, String)>;

/// A file with what to do to it.
struct Work {
    path: PathBuf,
    editor: Entity<Editor>,
    /// Its text when it was saved.
    text: Arc<Document>,
    steps: Vec<Step>,
}

impl Step {
    /// What it is called in the Edit menu (`ReformatCodeProcessor.getCommandName` and the other two's).
    fn name(self, cx: &App) -> Option<SharedString> {
        match self {
            Self::OptimizeImports => ActionTexts::message("messages.CodeInsightBundle", "process.optimize.imports", &[], cx),
            Self::CleanUp => ActionTexts::message("messages.LangBundle", "code.cleanup", &[], cx),
            Self::Reformat => ActionTexts::text("ReformatCode", None, cx),
        }
    }

    fn is_on(self, actions: &ActionsOnSave, file_type: &str) -> bool {
        match self {
            Self::OptimizeImports => actions.optimize_imports.is_on && actions.optimize_imports.is_for(file_type),
            Self::CleanUp => actions.clean_up,
            Self::Reformat => actions.format.is_on && actions.format.is_for(file_type),
        }
    }

    fn can(self, client: &Client) -> bool {
        match self {
            Self::OptimizeImports => client.has_source_action(SourceAction::OrganizeImports),
            Self::CleanUp => client.has_source_action(SourceAction::FixAll),
            Self::Reformat => client.formats(),
        }
    }
}

impl LanguageServers {
    /// Does what the project's settings say to files that were just saved, one after another (`runActionsOnSave`).
    pub(crate) fn act_on_save(&self, saved: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        let actions = ActionsOnSave::of(self.root());
        let editors = self.editors().read(cx);
        let work = saved.iter().filter(|path| path.starts_with(self.root()) && !editors.is_excluded(path)).filter_map(|path| {
            let file_type = file_type::of_file(path).name;
            let steps = [Step::OptimizeImports, Step::CleanUp, Step::Reformat].into_iter();
            let steps: Vec<_> =
                steps.filter(|step| step.is_on(&actions, file_type) && self.clients_of(path).any(|client| step.can(client))).collect();
            let editor = editors.cached_editor(path).filter(|_| !steps.is_empty())?;
            let text = editor.read(cx).document().clone();
            Some(Work { path: path.clone(), editor, text, steps })
        });
        let work: Vec<_> = work.collect();
        if work.is_empty() {
            return;
        }
        // `FormatOnSaveAction`: only in a project with version control (`VcsFacade.hasActiveVcss`).
        let only_changed_lines = actions.only_changed_lines && jolt_git::Repository::discover(self.root()).is_some();
        let done = cx.spawn_in(window, async move |this, cx| {
            for work in work {
                let path = work.path.clone();
                if act_on(&this, work, only_changed_lines, cx).await.is_none() {
                    log::debug!("{}: edited before the actions on save were done", path.display());
                }
            }
        });
        let title = ActionTexts::message("messages.IdeBundle", "actions.on.save.background.progress", &[], cx).unwrap_or_default();
        self.wait_for(&title, done, cx).detach();
    }

    /// Asks a server what a step changes in the file's text; none if there is no one to ask.
    fn ask(&self, step: Step, path: &Path, text: &Arc<Document>, only_changed: bool, cx: &App) -> Option<LocalBoxFuture<'static, Edits>> {
        let client = self.clients_of(path).find(|client| step.can(client))?.clone();
        if client.text(path).is_none_or(|known| known != *text.rope()) {
            log::warn!("{client}: has another text of {}, so {step:?} isn't done on save", path.display());
            return None;
        }
        let (path, text) = (path.to_path_buf(), text.clone());
        let source = match step {
            Step::OptimizeImports => SourceAction::OrganizeImports,
            Step::CleanUp => SourceAction::FixAll,
            Step::Reformat if only_changed => {
                // Few servers format a part of a file, so it is done to all of it, for the parts wanted.
                let formatted = client.formatted_text(&path, None, text.indent_style())?;
                let executor = cx.background_executor().clone();
                let edits = async move {
                    let Some(formatted) = formatted.await else { return Vec::new() };
                    let edits = executor.spawn(async move {
                        let text = text.contents();
                        edits_of(&text, &formatted, &crate::editor_area::changed_lines(&path, &text))
                    });
                    edits.await
                };
                return Some(edits.boxed_local());
            }
            Step::Reformat => {
                let asked = client.format(&path, None, text.indent_style())?;
                let edits = async move {
                    match asked.await {
                        Ok(edits) => placed(&text, &edits),
                        // Code that has errors, mostly.
                        Err(error) => {
                            log::info!("{client}: {} wasn't formatted on save: {error}", path.display());
                            Vec::new()
                        }
                    }
                };
                return Some(edits.boxed_local());
            }
        };
        let asked = client.source_changes(&path, source)?;
        let edits = async move {
            match asked.await {
                Ok((changes, None)) if changes.iter().all(|change| matches!(change, FileChange::Edit { path: of, .. } if *of == path)) => {
                    let edits = changes.into_iter().flat_map(|change| match change {
                        FileChange::Edit { edits, .. } => edits,
                        _ => Vec::new(),
                    });
                    placed(&text, &edits.collect::<Vec<_>>())
                }
                Ok(_) => {
                    log::warn!("{client}: {source:?} does more than change {}, and isn't done on save", path.display());
                    Vec::new()
                }
                Err(error) => {
                    log::warn!("{client}: {source:?} failed on save: {error}");
                    Vec::new()
                }
            }
        };
        Some(edits.boxed_local())
    }
}

fn placed(text: &Document, edits: &[FileEdit]) -> Edits {
    let placed = placed_edits(text.rope(), edits).unwrap_or_default();
    placed.into_iter().map(|(range, edit)| (range, edit.new_text)).collect()
}

/// Does all to one file, as one step to undo in its editor, and saves it (`runDocumentUpdatingActionsOnSaveAndSaveDocument`);
/// none if it was edited meanwhile, which ends it.
async fn act_on(servers: &WeakEntity<LanguageServers>, work: Work, only_changed: bool, cx: &mut AsyncWindowContext) -> Option<()> {
    let Work { path, editor, mut text, steps } = work;
    let mut has_changed = false;
    for step in steps {
        let asked = servers.read_with(cx, |servers, cx| servers.ask(step, &path, &text, only_changed, cx)).ok()?;
        let Some(asked) = asked else { continue };
        let edits = asked.await;
        text = editor.update(cx, |editor, cx| {
            if !editor.document().same_text(&text) {
                return None;
            }
            if !edits.is_empty() {
                if has_changed {
                    editor.join_next_step();
                }
                has_changed = true;
                let name = step.name(cx);
                editor.in_named_command(name, |editor| editor.replace_ranges(&edits, cx));
            }
            Some(editor.document().clone())
        })?;
    }
    if !has_changed {
        return Some(());
    }
    let editors = servers.read_with(cx, |servers, _| servers.editors().clone()).ok()?;
    cx.update(|window, cx| {
        let is_same = editor.read(cx).document().same_text(&text);
        is_same.then(|| editors.update(cx, |editors, cx| editors.save_again(&path, window, cx)))
    })
    .ok()?
}

/// What makes `text` like `new` in the lines `wanted`, and where lines are added beside them.
fn edits_of(text: &str, new: &str, wanted: &[Range<usize>]) -> Edits {
    let (old_lines, new_lines) = (Lines::of(text), Lines::of(new));
    let mut edits = Edits::new();
    for range in compute(text, new).into_iter().flat_map(by_line) {
        let (from, to) = (range.vcs_line1, range.vcs_line2);
        let is_wanted = wanted
            .iter()
            .any(|lines| if from == to { lines.start <= from && from <= lines.end } else { from < lines.end && lines.start < to });
        if !is_wanted {
            continue;
        }
        // The last line has no line break to go with it, so the one before it does.
        let at_end = to == old_lines.count() || range.line2 == new_lines.count();
        let lines = at_end && from > 0 && range.line1 > 0;
        let old = old_lines.range(from..to, lines);
        let start = text[..old.start].chars().count();
        edits.push((start..start + text[old].chars().count(), new[new_lines.range(range.line1..range.line2, lines)].to_owned()));
    }
    edits
}

/// A change of lines one for one, a line at a time.
fn by_line(range: LineStatusRange) -> Vec<LineStatusRange> {
    let count = range.line2 - range.line1;
    if count == 0 || count != range.vcs_line2 - range.vcs_line1 {
        return vec![range];
    }
    let line = |at: usize| {
        let (line1, vcs_line1) = (range.line1 + at, range.vcs_line1 + at);
        LineStatusRange { line1, line2: line1 + 1, vcs_line1, vcs_line2: vcs_line1 + 1 }
    };
    (0..count).map(line).collect()
}

/// Where a text's lines start, and its length.
struct Lines(Vec<usize>);

impl Lines {
    fn of(text: &str) -> Self {
        let after = text.bytes().enumerate().filter(|(_, byte)| *byte == b'\n').map(|(at, _)| at + 1);
        Self(std::iter::once(0).chain(after).chain([text.len()]).collect())
    }

    fn count(&self) -> usize {
        self.0.len() - 1
    }

    /// The bytes of some lines with the breaks after them, or with those before them.
    fn range(&self, lines: Range<usize>, with_breaks_before: bool) -> Range<usize> {
        let at = |line: usize| if with_breaks_before && line < self.count() { self.0[line] - 1 } else { self.0[line] };
        at(lines.start)..at(lines.end)
    }
}

/// The types of files for which some server has the action, as far as is known: one that doesn't run may have it.
fn applicable_types(root: &Path, action: TypedAction, cx: &App) -> Vec<FileTypeChoice> {
    let step = match action {
        TypedAction::Format => Step::Reformat,
        TypedAction::OptimizeImports => Step::OptimizeImports,
    };
    let workbenches = cx.windows().into_iter().filter_map(|window| window.downcast::<Workbench>()?.read(cx).ok());
    let Some(servers) = workbenches.map(|workbench| workbench.language_servers.read(cx)).find(|servers| servers.root() == root) else {
        return Vec::new();
    };
    let types = file_type::all().into_iter().filter(|file_type| servers.may_serve(file_type, |client| step.can(client)));
    types.map(|found| FileTypeChoice { name: found.name, text: found.display_name.into(), icon: found.icon.into() }).collect()
}

/// Tells the settings which types of files there are to choose from.
pub(crate) fn init(cx: &mut App) {
    cx.set_global(ApplicableTypes(std::rc::Rc::new(applicable_types)));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(text: &str, new: &str, wanted: &[Range<usize>]) -> String {
        let mut chars: Vec<char> = text.chars().collect();
        for (range, with) in edits_of(text, new, wanted).into_iter().rev() {
            chars.splice(range, with.chars());
        }
        chars.into_iter().collect()
    }

    #[test]
    fn only_wanted_lines_become_new() {
        let (text, new) = ("a \nb \nc \n", "a\nb\nc\n");
        assert_eq!(after(text, new, &[1..2]), "a \nb\nc \n");
        assert_eq!(after(text, new, &[0..1, 2..3]), "a\nb \nc\n");
        assert_eq!(after(text, new, &[]), text);
        assert_eq!(after(text, new, &[0..4]), new);
    }

    #[test]
    fn lines_are_added_and_removed_beside_wanted_ones() {
        assert_eq!(after("a\nb\nc\n", "a\n\nb\nc\n", &[1..2]), "a\n\nb\nc\n");
        assert_eq!(after("a\nb\nc\n", "a\n\nb\nc\n", &[2..3]), "a\nb\nc\n");
        assert_eq!(after("a\n\n\nb\n", "a\n\nb\n", &[0..4]), "a\n\nb\n");
        assert_eq!(after("é { x }\nz", "é {\n    x\n}\nz", &[0..1]), "é {\n    x\n}\nz");
    }

    #[test]
    fn the_end_of_a_text_follows_too() {
        assert_eq!(after("a\nb", "a\nb\n", &[1..2]), "a\nb\n");
        assert_eq!(after("a\nb\n\n", "a\nb\n", &[1..4]), "a\nb\n");
        assert_eq!(after("a", "b\n", &[0..1]), "b\n");
        assert_eq!(after("a\nb", "a\nc", &[1..2]), "a\nc");
        assert_eq!(after("", "a\n", &[0..1]), "a\n");
    }
}
