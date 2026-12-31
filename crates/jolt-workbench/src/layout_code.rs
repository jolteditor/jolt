// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/actions/AbstractLayoutCodeProcessor.kt
// - platform/lang-impl/src/com/intellij/codeInsight/actions/FileInEditorProcessor.java
// - platform/lang-impl/src/com/intellij/codeInsight/actions/LastRunReformatCodeOptionsProvider.java
// - platform/lang-impl/src/com/intellij/codeInsight/actions/LayoutCodeInfoCollector.java
// - platform/lang-impl/src/com/intellij/codeInsight/actions/ReformatCodeAction.java
// - platform/lang-impl/src/com/intellij/codeInsight/actions/ShowReformatFileDialog.java
// - platform/lsp-impl/src/impl/features/formatter/LspFormattingService.kt

//! Reformats an open file, optimizes its imports and cleans it up, by its language servers: for Reformat Code with what
//! its dialog was last told, and after saving.

mod bulk;
mod dialog;
mod edits;
mod files_dialogs;

use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use futures::FutureExt as _;
use futures::future::LocalBoxFuture;
use gpui::{App, AppContext as _, AsyncWindowContext, Entity, SharedString, WeakEntity, Window};
use jolt_editor::{Document, Editor};
use jolt_lsp::{Client, FileChange, FileEdit, SourceAction, edited, placed_edits};
use jolt_settings::AppProperties;
use jolt_ui::PerformAction;
use jolt_ui::balloon::Position;
use jolt_ui::editor_hint::{EditorHint, HintLink, HintLinkColors};
use jolt_ui::popup_menu::{ActionShortcuts, ActionTexts};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::editor_area::{Base, FileChanges};
use crate::language_servers::LanguageServers;
use crate::main_menu::message;
pub(crate) use dialog::show as show_dialog;
use edits::{Edits, changed_lines_between, edits_of};
pub(crate) use files_dialogs::{is_available, start};

pub(crate) const SHOW_DIALOG: &str = "ShowReformatFileDialog";
const CODE_INSIGHT: &str = "messages.CodeInsightBundle";
const LANG: &str = "messages.LangBundle";
const CHANGED: &str = "The text has changed meanwhile";

/// `LastRunReformatCodeOptionsProvider`'s keys.
const OPTIMIZE_IMPORTS_KEY: &str = "LayoutCode.optimizeImports";
const CODE_CLEANUP_KEY: &str = "LayoutCode.codeCleanup";
const PROCESS_CHANGED_TEXT_KEY: &str = "LayoutCode.processChangedText";

/// In the order that they are done. IntelliJ reformats first, but its other actions format what they change themselves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    OptimizeImports,
    CleanUp,
    Reformat,
}

impl Step {
    /// What an action on files does.
    pub(crate) fn of(action: &str) -> Option<Self> {
        match action {
            "ReformatCode" => Some(Self::Reformat),
            "OptimizeImports" => Some(Self::OptimizeImports),
            _ => None,
        }
    }

    /// What it is called in the Edit menu (`ReformatCodeProcessor.getCommandName` and the other two's).
    fn name(self, cx: &App) -> Option<SharedString> {
        match self {
            Self::OptimizeImports => ActionTexts::message(CODE_INSIGHT, "process.optimize.imports", &[], cx),
            Self::CleanUp => ActionTexts::message(LANG, "code.cleanup", &[], cx),
            Self::Reformat => ActionTexts::text("ReformatCode", None, cx),
        }
    }

    pub(crate) fn can(self, client: &Client) -> bool {
        match self {
            Self::OptimizeImports => client.has_source_action(SourceAction::OrganizeImports),
            Self::CleanUp => client.has_source_action(SourceAction::FixAll),
            Self::Reformat => client.formats() || client.formats_ranges(),
        }
    }
}

/// What of a text to change (`TextRangeType`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Whole,
    /// What isn't the same in version control.
    Changed(Base),
    Selected(Range<usize>),
}

impl Part {
    /// The lines of it; none for all.
    fn lines(&self, text: &Document, contents: &str) -> Option<Vec<Range<usize>>> {
        match self {
            Self::Whole => None,
            Self::Changed(base) => Some(base.changed_lines(contents)),
            Self::Selected(range) => {
                let ((first, _), (last, column)) = (text.position_of(range.start), text.position_of(range.end));
                let ends_before = column == 0 && last > first;
                Some(vec![first..if ends_before { last } else { last + 1 }])
            }
        }
    }

    /// The same after `edits`.
    fn after(self, edits: &Edits) -> Self {
        let Self::Selected(range) = self else { return self };
        let moved = |offset: usize| {
            let before = edits.iter().filter(|(range, _)| range.end <= offset && range.start < offset);
            offset.saturating_add_signed(before.map(|(range, text)| text.chars().count() as isize - range.len() as isize).sum())
        };
        Self::Selected(moved(range.start)..moved(range.end))
    }
}

impl LanguageServers {
    /// Asks a server what a step changes in a part of a file's text; none if there is no one to ask.
    fn ask(
        &self,
        step: Step,
        path: &MachinePath,
        text: &Arc<Document>,
        part: &Part,
        cx: &App,
    ) -> Option<LocalBoxFuture<'static, Result<Edits, String>>> {
        let client = self.clients_of(path).find(|client| step.can(client))?.clone();
        if client.text(path).is_none_or(|known| known != *text.rope()) {
            log::warn!("{client}: has another text of {} than {step:?} is for", path.display());
            return Some(futures::future::ready(Err(CHANGED.to_owned())).boxed_local());
        }
        let (path, text, part) = (path.to_path_buf(), text.clone(), part.clone());
        let asked = match step {
            Step::Reformat => {
                let range = match &part {
                    Part::Selected(range) if client.formats_ranges() => Some(range.clone()),
                    _ => (!client.formats()).then(|| 0..text.len_chars()),
                };
                let is_done = matches!(&part, Part::Selected(selected) if range.as_ref() == Some(selected));
                let asked = client.format(&path, range, text.indent_style())?;
                let text = text.clone();
                let edits = async move { asked.await.map(|edits| placed(&text, &edits)).map_err(jolt_lsp::message) };
                if is_done {
                    return Some(edits.boxed_local());
                }
                edits.boxed_local()
            }
            Step::OptimizeImports => source_edits(&client, &path, &text, SourceAction::OrganizeImports)?,
            Step::CleanUp => source_edits(&client, &path, &text, SourceAction::FixAll)?,
        };
        // Few servers change a part of a file, so it is done to all of it, for the lines wanted.
        let executor = cx.background_executor().clone();
        let edits = async move {
            let edits = asked.await?;
            if part == Part::Whole || edits.is_empty() {
                return Ok(edits);
            }
            let narrowed = executor.spawn(async move {
                let (contents, new) = (text.contents(), edited(text.rope(), &edits));
                part.lines(&text, &contents).map_or(edits, |lines| edits_of(&contents, &new, &lines))
            });
            Ok(narrowed.await)
        };
        Some(edits.boxed_local())
    }
}

/// What an action of a server for all of a file changes in it.
fn source_edits(
    client: &Client,
    path: &MachinePath,
    text: &Arc<Document>,
    source: SourceAction,
) -> Option<LocalBoxFuture<'static, Result<Edits, String>>> {
    let asked = client.source_changes(path, source)?;
    let (path, text) = (path.to_path_buf(), text.clone());
    let edits = async move {
        let (changes, command) = asked.await?;
        let mut edits = Vec::new();
        for change in changes {
            match change {
                FileChange::Edit { path: of, edits: more, .. } if of == path => edits.extend(more),
                _ => return Err("The language server wants to change other files too".to_owned()),
            }
        }
        match command {
            Some(command) => Err(format!("The language server wants to run {} for it", command.command)),
            None => Ok(placed(&text, &edits)),
        }
    };
    Some(edits.boxed_local())
}

fn placed(text: &Document, edits: &[FileEdit]) -> Edits {
    let placed = placed_edits(text.rope(), edits).unwrap_or_default();
    placed.into_iter().map(|(range, edit)| (range, edit.new_text)).collect()
}

/// What came of the steps.
pub(crate) struct Done {
    pub text: Arc<Document>,
    /// Those that changed something, each with how many lines.
    pub changed: Vec<(Step, usize)>,
    pub failures: Vec<(Step, String)>,
}

/// Does steps to an open file's text, each to a part of it, as one step to undo in its editor, called `name` or as the last
/// one; none if the text was edited meanwhile, which ends it.
pub(crate) async fn lay_out_editor(
    servers: &WeakEntity<LanguageServers>,
    path: &MachinePath,
    editor: &Entity<Editor>,
    text: Arc<Document>,
    steps: Vec<(Step, Part)>,
    name: Option<SharedString>,
    cx: &mut AsyncWindowContext,
) -> Option<Done> {
    let mut has_changes = false;
    let change = |step: Step, before: &Arc<Document>, edits: &Edits, cx: &mut AsyncWindowContext| {
        editor.update(cx, |editor, cx| {
            if !editor.document().same_text(before) {
                return None;
            }
            if !edits.is_empty() {
                if std::mem::replace(&mut has_changes, true) {
                    editor.join_next_step();
                }
                let name = name.clone().or_else(|| step.name(cx));
                editor.in_named_command(name, |editor| editor.replace_ranges(edits, cx));
            }
            Some(editor.document().clone())
        })
    };
    lay_out(servers, path, text, steps, change, cx).await
}

/// Does steps to a file's text, each to a part of it. `change` makes the edits of each, also when there are none, in what has
/// the text, and gives the text after them; it ends with none from it.
async fn lay_out(
    servers: &WeakEntity<LanguageServers>,
    path: &MachinePath,
    text: Arc<Document>,
    steps: Vec<(Step, Part)>,
    mut change: impl FnMut(Step, &Arc<Document>, &Edits, &mut AsyncWindowContext) -> Option<Arc<Document>>,
    cx: &mut AsyncWindowContext,
) -> Option<Done> {
    let mut done = Done { text, changed: Vec::new(), failures: Vec::new() };
    let mut all_edits: Vec<Edits> = Vec::new();
    for (step, part) in steps {
        let part = all_edits.iter().fold(part, |part, edits| part.after(edits));
        let asked = servers.read_with(cx, |servers, cx| servers.ask(step, path, &done.text, &part, cx)).ok()?;
        let Some(asked) = asked else { continue };
        let edits = match asked.await {
            Ok(edits) => edits,
            Err(error) => {
                done.failures.push((step, error));
                Vec::new()
            }
        };
        let before = done.text.clone();
        done.text = change(step, &before, &edits, cx)?;
        if edits.is_empty() {
            continue;
        }
        all_edits.push(edits);
        // Some servers replace all of a text that stays the same.
        let after = done.text.clone();
        let lines = cx.background_executor().spawn(async move { changed_lines_between(&before.contents(), &after.contents()) }).await;
        if lines > 0 {
            done.changed.push((step, lines));
        }
    }
    Some(done)
}

/// What Reformat Code does to a file (`LayoutCodeOptions`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Options {
    pub part: Part,
    pub optimizes_imports: bool,
    pub cleans_up: bool,
}

/// What the dialog was told the last time (`LastRunReformatCodeOptionsProvider`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct LastRun {
    optimizes_imports: bool,
    cleans_up: bool,
    only_changes: bool,
}

impl LastRun {
    fn load() -> Self {
        let is_on = |key: &str| AppProperties::get(key).and_then(|value| value.as_bool()).unwrap_or_default();
        Self {
            optimizes_imports: is_on(OPTIMIZE_IMPORTS_KEY),
            cleans_up: is_on(CODE_CLEANUP_KEY),
            only_changes: is_on(PROCESS_CHANGED_TEXT_KEY),
        }
    }
}

fn selection(editor: &Entity<Editor>, cx: &App) -> Option<Range<usize>> {
    let (start, end) = editor.read(cx).selected_range();
    (start != end).then_some(start..end)
}

/// What `HEAD` has of a file.
pub(crate) fn base_of(path: &MachinePath, cx: &mut App) -> gpui::Task<Base> {
    let (repository, path) = (crate::git::Repository::discover(path, cx), path.to_path_buf());
    cx.background_spawn(async move { Base::of(repository.as_ref(), &path).await })
}

/// `ReformatCodeAction` in an editor: the selected text, or what the dialog was last told.
pub(crate) fn reformat(
    servers: &WeakEntity<LanguageServers>,
    path: &MachinePath,
    editor: Entity<Editor>,
    window: &mut Window,
    cx: &mut App,
) {
    let last = LastRun::load();
    let (servers, path) = (servers.clone(), path.to_path_buf());
    let options = move |part: Part| Options { part, optimizes_imports: last.optimizes_imports, cleans_up: false };
    if let Some(range) = selection(&editor, cx) {
        return run(servers, path, editor, options(Part::Selected(range)), window, cx);
    }
    if !last.only_changes {
        return run(servers, path, editor, options(Part::Whole), window, cx);
    }
    let base = base_of(&path, cx);
    window
        .spawn(cx, async move |cx| {
            // `isChangeNotTrackedForFile`.
            let options = options(match base.await {
                Base::NoRepository | Base::Untracked => Part::Whole,
                base => Part::Changed(base),
            });
            cx.update(|window, cx| run(servers, path, editor, options, window, cx)).ok();
        })
        .detach();
}

/// `FileInEditorProcessor.processCode`, once the file may be changed.
fn run(
    servers: WeakEntity<LanguageServers>,
    path: MachinePathBuf,
    editor: Entity<Editor>,
    options: Options,
    window: &mut Window,
    cx: &mut App,
) {
    editor.update(cx, |editor, cx| {
        let start = move |_: &mut Editor, window: &mut Window, cx: &mut gpui::Context<Editor>| {
            let editor = cx.entity();
            window.defer(cx, move |window, cx| run_writable(servers, path, editor, options, window, cx));
        };
        editor.change_with_access(start, window, cx);
    });
}

fn run_writable(
    servers: WeakEntity<LanguageServers>,
    path: MachinePathBuf,
    editor: Entity<Editor>,
    options: Options,
    window: &mut Window,
    cx: &mut App,
) {
    let text = editor.read(cx).document().clone();
    let is_selection = matches!(options.part, Part::Selected(_));
    let mut steps = Vec::new();
    if options.optimizes_imports && !is_selection {
        steps.push((Step::OptimizeImports, Part::Whole));
    }
    if options.cleans_up {
        steps.push((Step::CleanUp, options.part.clone()));
    }
    steps.push((Step::Reformat, options.part.clone()));
    // The outermost processor's.
    let name = match options.cleans_up {
        true => ActionTexts::message(CODE_INSIGHT, "command.cleanup.code", &[], cx),
        false => Step::Reformat.name(cx),
    };
    let base = if let Part::Changed(base) = &options.part { Some(base.clone()) } else { None };
    let only_changes = base.is_some();
    let changes = {
        let text = text.clone();
        cx.background_spawn(async move { base.is_none_or(|base| base.changes(&text.contents()) == FileChanges::Some) })
    };
    servers
        .update(cx, |servers, cx| {
            let done = cx.spawn_in(window, {
                let editor = editor.clone();
                async move |this, cx| (lay_out_editor(&this, &path, &editor, text, steps, name, cx).await, changes.await)
            });
            let done = servers.wait_for("Reformatting code\u{2026}", done, cx);
            cx.spawn_in(window, async move |_, cx| {
                let Some((done, has_changes)) = done.await else { return };
                cx.update(|_, cx| {
                    let Some(done) = done else { return editor.update(cx, |editor, cx| editor.error_hint(CHANGED, cx)) };
                    if let Some((_, error)) = done.failures.into_iter().next() {
                        return editor.update(cx, |editor, cx| editor.error_hint(error, cx));
                    }
                    if !is_selection {
                        let hint = hint(&notice(only_changes, has_changes, &done.changed, cx), &editor, cx);
                        editor.update(cx, |editor, cx| editor.hint_under_caret(hint, cx));
                    }
                })
                .ok();
            })
            .detach();
        })
        .ok();
}

/// What was done (`FormattedMessageBuilder.getMessage`).
fn notice(only_changes: bool, has_changes: bool, changed: &[(Step, usize)], cx: &App) -> String {
    let lines = changed.iter().find(|(step, _)| *step == Step::Reformat).map(|(_, lines)| *lines);
    let has_optimized = changed.iter().any(|(step, _)| *step == Step::OptimizeImports);
    let lang = |key: &str| message(LANG, key, &[], cx);
    if lines.is_none() && !has_optimized && has_changes {
        let key = if only_changes { "already.formatted" } else { "content.already.formatted" };
        return lang(&format!("formatter.in.editor.message.{key}"));
    }
    let first = match lines {
        Some(lines) => {
            let since = if only_changes { lang("formatter.in.editor.message.changes.since.last.revision") } else { String::new() };
            Some(message(CODE_INSIGHT, "hint.text.formatted.line", &[&lines.to_string()], cx) + &since)
        }
        None if !has_changes => Some(lang("formatter.in.editor.message.no.changes.since.last.revision")),
        None => None,
    };
    let imports = has_optimized.then(|| message(CODE_INSIGHT, "hint.text.imports.optimized", &[], cx));
    first.into_iter().chain(imports).collect::<Vec<_>>().join("\n")
}

/// The notice with a link to the dialog under it (`getFooter`).
fn hint(text: &str, editor: &Entity<Editor>, cx: &App) -> EditorHint {
    let footer = message(LANG, "formatter.in.editor.link.show.reformat.dialog", &[], cx);
    let link = footer.split_once('>').and_then(|(_, rest)| rest.split_once("</a>"));
    let (link, rest) = link.map_or((footer.clone(), String::new()), |(link, rest)| (link.to_owned(), rest.to_owned()));
    let shortcut = ActionShortcuts::text(SHOW_DIALOG, cx).unwrap_or_default();
    let editor = editor.downgrade();
    let show = move |window: &mut Window, cx: &mut App| {
        if let Some(editor) = editor.upgrade() {
            window.focus(&gpui::Focusable::focus_handle(editor.read(cx), cx), cx);
            window.dispatch_action(Box::new(PerformAction { id: SHOW_DIALOG.into() }), cx);
        }
    };
    let link = HintLink { text: link.into(), suffix: format!("{rest}{shortcut}").into(), run: Rc::new(show), colors: HintLinkColors::Gray };
    EditorHint::new(text.to_owned(), Position::Below).link(link)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(part: Part) -> Option<Vec<Range<usize>>> {
        let text = "ab\ncd\nef\n";
        part.lines(&Document::from_text(text), text)
    }

    #[test]
    fn a_selection_takes_the_lines_it_has_text_of() {
        assert_eq!(lines(Part::Whole), None);
        assert_eq!(lines(Part::Selected(1..2)), Some(vec![0..1]));
        assert_eq!(lines(Part::Selected(1..3)), Some(vec![0..1]));
        assert_eq!(lines(Part::Selected(1..4)), Some(vec![0..2]));
        assert_eq!(lines(Part::Selected(3..9)), Some(vec![1..3]));
    }

    #[test]
    fn a_selection_moves_with_the_edits_before_and_in_it() {
        let after = |edits: &[(Range<usize>, &str)]| {
            Part::Selected(4..8).after(&edits.iter().map(|(range, text)| (range.clone(), (*text).to_owned())).collect())
        };
        assert_eq!(after(&[(0..2, "")]), Part::Selected(2..6));
        assert_eq!(after(&[(5..6, "xyz")]), Part::Selected(4..10));
        assert_eq!(after(&[(8..9, "xyz")]), Part::Selected(4..8));
        let changed = Part::Changed(Base::New);
        assert_eq!(changed.clone().after(&vec![(0..1, String::new())]), changed);
    }
}
