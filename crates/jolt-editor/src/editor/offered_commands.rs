// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/completion/command/CommandCompletionService.kt
// - platform/lang-impl/src/com/intellij/codeInsight/completion/command/CommandInsertHandler.kt
// - platform/lang-impl/src/com/intellij/codeInsight/completion/command/commands/DirectErrorFixCompletionCommand.kt
// - platform/lang-impl/src/com/intellij/codeInsight/completion/command/commands/DirectInspectionFixCompletionCommand.kt
// - platform/lang-impl/src/com/intellij/codeInsight/completion/command/commands/IntentionCompletionCommand.kt
// - platform/lang-impl/src/com/intellij/codeInsight/completion/command/commands/PsiElementCommentCompletionCommand.kt

//! Commands among the suggestions of an editor: finding them, what they are about, and doing them.

use std::ops::Range;

use jolt_ui::popup_menu::{ActionShortcuts, ActionTexts};

use super::completion::{CompletionItem, PrefixMatcher, Session};
use super::*;
use crate::command_completion::{
    Abilities, Act, Command, Invocation, after, commands, has_ranges, is_listed, name_of_action, range_to_delete, texts_of,
};
use crate::feature_usage::{FILTER_COMMANDS, FeatureUsage};
use crate::settings::CompletionSettings;
use crate::{ChangedText, ContextAction};

/// The actions among the commands that change the text by themselves.
const CHANGE_TEXT: [&str; 7] =
    ["CommentByLineComment", "OptimizeImports", "IntroduceVariable", "IntroduceConstant", "IntroduceField", "ExtractMethod", "Inline"];

/// `MAX_COUNT_TO_SHOW_HINT`, and the one before those.
const MOST_FILTER_HINTS: u32 = 6;
/// `CodeInsightBundle`'s `command.completion.tag`.
const TAG: &str = "Tag:";

/// What a server is asked about.
#[derive(Clone)]
pub struct CommandRequest {
    /// The text without what is typed for commands, in which the places are, and where that is.
    pub text: Arc<Document>,
    pub start: usize,
    /// Where to look for fixes and other actions.
    pub places: Vec<usize>,
    /// What to take out into something new.
    pub expression: Option<Range<usize>>,
    pub flow: Option<Range<usize>>,
    /// A name to put what it stands for in place of.
    pub name: Option<Range<usize>>,
}

/// Something that can be done there.
#[derive(Clone)]
pub enum FoundCommand {
    /// To run once those characters are gone.
    Action(ContextAction),
    /// An action of [`super::renaming::REFACTORINGS`], with what to select for it.
    Refactoring(&'static str, Range<usize>),
}

/// Knows what else can be done with code before what is typed for a command.
pub trait CommandProvider {
    fn find(&self, request: CommandRequest, cx: &mut App) -> Option<gpui::Task<Vec<FoundCommand>>>;
    /// Whether it formats a part of a text, and not only the whole.
    fn formats_parts(&self, cx: &App) -> bool;
    /// Finds `text` with a part of it formatted, if that changes it. What is typed for the command is at `start`.
    fn formatted(&self, text: Arc<Document>, start: usize, range: Range<usize>, cx: &mut App) -> Option<gpui::Task<Option<String>>>;
}

/// What shows beside the list for the selected command.
#[derive(Clone)]
pub enum CommandPreview {
    Text(SharedString),
    /// What it makes of the text without what is typed for it.
    Changed {
        of: Arc<Document>,
        changed: ChangedText,
        /// To show if it changes nothing.
        unchanged: Option<SharedString>,
    },
}

/// A command as an item of the list.
pub struct Entry {
    command: Command,
    tags: Vec<String>,
    /// Which of its names this is for.
    tag: usize,
}

impl Entry {
    pub(super) fn priority(&self) -> i32 {
        self.command.priority
    }

    /// Whether it is listed for what `matcher` is for.
    pub(super) fn matches(&self, matcher: &PrefixMatcher) -> bool {
        is_listed(&matcher.prefix, &self.tags, self.tag, &|text| matcher.fragments(text))
    }

    /// The texts that stand for it.
    pub(super) fn texts(&self) -> Vec<String> {
        texts_of(&self.tags, self.tag)
    }

    /// The part of the item's text that isn't a name.
    pub(super) fn grayed(&self) -> Range<usize> {
        let name = self.tags[0].chars().count();
        if self.tag == 0 { 0..0 } else { name..name + 1 + TAG.len() }
    }
}

/// The commands for one place.
#[derive(Default)]
pub(super) struct Offered {
    /// Where what is typed for them starts, and how many dots it had.
    place: Option<(usize, bool)>,
    /// The text without it.
    without: Option<Arc<Document>>,
    commands: Vec<Command>,
    found: Vec<ContextAction>,
    /// What servers are asked for.
    request: Option<gpui::Task<()>>,
}

impl Offered {
    /// Whether there may be more.
    pub fn is_waiting(&self) -> bool {
        self.request.is_some()
    }

    pub fn commands_are_empty(&self) -> bool {
        self.commands.is_empty()
    }

    pub fn items(&self, cx: &App) -> Vec<CompletionItem> {
        let item = |command: &Command, tags: &[String], tag: usize| {
            let text = if tag == 0 { tags[0].clone() } else { format!("{} {TAG} '{}'", tags[0], tags[tag]) };
            let shortcut = command.shortcut.and_then(|action| ActionShortcuts::text(action, cx)).filter(|text| !text.is_empty());
            CompletionItem {
                text: text.into(),
                tail: "".into(),
                type_text: shortcut.map_or("".into(), |shortcut| format!(" ({shortcut})").into()),
                icon: Some(command.icon.into()),
                bold: false,
                strikeout: false,
                match_text: tags[0].clone().into(),
                sort_text: None,
                before: None,
                after: (0, 0),
                insert: "".into(),
                is_snippet: false,
                is_word: false,
                template: None,
                postfix: None,
                command: Some(Rc::new(Entry { command: command.clone(), tags: tags.to_vec(), tag })),
                details: Rc::new(|_| None),
            }
        };
        let of_command = |command| {
            let tags = Command::tags(command);
            (0..tags.len()).map(|tag| item(command, &tags, tag)).collect::<Vec<_>>()
        };
        self.commands.iter().flat_map(of_command).collect()
    }
}

/// `DirectIntentionCommandProvider`: what a server found, as a command.
fn command_of(action: &ContextAction, index: usize) -> Command {
    let (priority, icon) = match action.fixes {
        Some(crate::Severity::Error) => (100, "expui/codeInsight/quickfixBulb.svg"),
        Some(crate::Severity::Warning) => (80, "expui/codeInsight/intentionBulb.svg"),
        Some(_) => (70, crate::command_completion::GRAY_BULB),
        None => (50, crate::command_completion::GRAY_BULB),
    };
    Command { icon, ..Command::new(action.text.to_string(), Some(priority), Act::Found(index)) }
}

impl Editor {
    pub fn set_command_provider(&mut self, provider: Option<Rc<dyn CommandProvider>>) {
        self.command_provider = provider;
    }

    /// Whether two dots ask for commands only.
    fn filters_commands(&self) -> bool {
        self.document.syntax().is_some_and(|syntax| !has_ranges(syntax.language().name))
    }

    /// Whether a dot can be for one here.
    pub(super) fn has_commands(&self, cx: &App) -> bool {
        let is_apart = self.one_line || self.viewer || self.has_selection() || !self.secondary.is_empty() || self.document.is_template();
        // `TemplateManagerImpl.getTemplateState`.
        !is_apart && self.templates.is_empty() && CompletionSettings::get(cx).commands && self.document.syntax().is_some()
    }

    /// What is typed for commands before the caret.
    pub(super) fn command_invocation(&self, cx: &App) -> Option<Invocation> {
        let caret = self.caret_offset();
        let is_within = || self.document.rope().get_char(caret).is_some_and(|c| c.is_alphanumeric() || c == '_');
        if !self.has_commands(cx) || is_within() {
            return None;
        }
        Invocation::find(&self.document, caret).filter(|found| found.range.start > 0)
    }

    fn command_abilities(&self, cx: &App) -> Abilities {
        let has_structure = self.navigation.has_structure(cx);
        Abilities {
            formats: self.can_refactor("ReformatCode", cx),
            renames: self.can_refactor("RenameElement", cx),
            organizes_imports: self.can_refactor("OptimizeImports", cx),
            navigates: has_structure,
            has_types: self.navigation.hierarchies(cx).1,
            documents: self.documentation_provider().is_some(),
            shows_parameters: has_structure,
            has_structure,
            has_templates: true,
        }
    }

    /// Finds the commands for what is before the dots, unless they are known. What a server adds comes later.
    pub(super) fn offer_commands(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let invocation = self.command_invocation(cx);
        let Some(session) = self.completion_session() else { return };
        let Some(invocation) = invocation else {
            session.offered = Offered::default();
            return;
        };
        let (place, explicit) = (Some((invocation.range.start, invocation.dots > 0)), session.explicit);
        if session.offered.place == place && !session.offered.commands.is_empty() {
            return;
        }
        let mut without = Document::clone(&self.document);
        without.replace(invocation.range.start, invocation.range.end, "");
        without.parse(Some(crate::statement_moving::PARSE_BUDGET));
        let at = invocation.range.start;
        let abilities = self.command_abilities(cx);
        let texts = |id: &str| ActionTexts::text(id, None, cx).map_or(id.to_owned(), |text| text.to_string());
        let found = commands(&without, at, invocation.dots, &abilities, &texts);
        let without = Arc::new(without);
        let mut offered = Offered { place, ..Offered::default() };
        // Dots end sentences, too.
        let found = found.filter(|(subject, _)| explicit || subject.comment.is_none());
        if let Some((subject, commands)) = found {
            offered.commands = commands;
            let rope = without.rope().clone();
            let chars = |range: &Range<usize>| rope.byte_to_char(range.start)..rope.byte_to_char(range.end);
            let request = CommandRequest {
                text: without.clone(),
                start: at,
                places: subject.places.iter().map(|place| rope.byte_to_char(*place)).collect(),
                expression: subject.expression.as_ref().map(chars),
                flow: subject.flow.as_ref().map(chars),
                name: subject.name.as_ref().filter(|_| !subject.is_declared).or(subject.called.as_ref()).map(chars),
            };
            // A line with only that has nothing that a server could tell of.
            let asks = invocation.dots > 0 && subject.comment.is_none() && subject.places.first().is_some_and(|_| subject.whole.is_some());
            let asked = self.command_provider.clone().filter(|_| asks).and_then(|provider| provider.find(request, cx));
            offered.request = asked.map(|asked| {
                cx.spawn_in(window, async move |this, cx| {
                    let found = asked.await;
                    this.update_in(cx, |_, window, cx| {
                        // The session owns this task.
                        cx.defer_in(window, move |this, window, cx| this.commands_found(place, found, window, cx));
                    })
                    .ok();
                })
            });
        }
        offered.without = Some(without);
        if let Some(session) = self.completion_session() {
            session.offered = offered;
        }
    }

    fn commands_found(&mut self, place: Option<(usize, bool)>, found: Vec<FoundCommand>, window: &mut Window, cx: &mut Context<Self>) {
        let text = |id: &str| name_of_action(&ActionTexts::text(id, None, cx).unwrap_or_default());
        let commands: Vec<_> = found
            .iter()
            .filter_map(|found| match found {
                FoundCommand::Refactoring(id, range) => {
                    // It is asked for at the name.
                    let selected = if *id == "Inline" { range.start..range.start } else { range.clone() };
                    let command = Command::new(text(id), Some(-150), Act::Perform(id, selected)).about(range.clone());
                    let synonyms: &[&str] = match *id {
                        "IntroduceVariable" => &["Extract local variable", "Introduce local variable"],
                        "IntroduceConstant" => &["Extract constant", "Introduce constant"],
                        "IntroduceField" => &["Extract field", "Introduce field"],
                        "ExtractMethod" => &["Extract method", "Introduce method"],
                        _ => &["inline", "insert"],
                    };
                    Some(Command { synonyms: synonyms.to_vec(), shortcut: Some(id), ..command })
                }
                FoundCommand::Action(_) => None,
            })
            .collect();
        let actions = found.into_iter().filter_map(|found| match found {
            FoundCommand::Action(action) => Some(action),
            FoundCommand::Refactoring(..) => None,
        });
        let Some(session) = self.completion_session().filter(|session| session.offered.place == place) else { return };
        session.offered.request = None;
        session.offered.found = actions.collect();
        let of_actions = session.offered.found.iter().enumerate().map(|(index, action)| command_of(action, index));
        let added: Vec<_> = of_actions.chain(commands).collect();
        session.offered.commands.extend(added);
        self.commands_changed(window, cx);
    }

    /// The part of the text that is typed for the item, if it is a command.
    pub(super) fn typed_for_command(&self, session: &Session) -> Option<Range<usize>> {
        session.invocation.as_ref().map(Invocation::typed)
    }

    /// `CommandCompletionLookupItemMatcher`: whether only commands are wanted, and templates beside them.
    pub(super) fn wants_only_commands(&self, session: &Session) -> bool {
        session.invocation.as_ref().is_some_and(|invocation| invocation.dots == 2)
            && self.filters_commands()
            && !session.offered.commands.is_empty()
    }

    /// `CommandCompletionHighlightingListener.updateItem`: what is typed for the selected command, and what it is about.
    pub(super) fn mark_command(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.completion_session() else { return };
        let entry = session.selected_item().and_then(|item| item.command.clone());
        let marks = entry.zip(session.invocation.clone()).map(|(entry, invocation)| {
            let start = invocation.range.start;
            let target = entry.command.target.clone().map(|target| target.start..target.end.min(start)).filter(|target| !target.is_empty());
            let typed = (invocation.range, "TEMPLATE_VARIABLE_ATTRIBUTES");
            std::iter::once(typed).chain(target.map(|target| (target, "SEARCH_RESULT_ATTRIBUTES"))).collect::<Vec<_>>()
        });
        match marks {
            Some(marks) => {
                self.marks_command = true;
                self.mark_ranges(marks, cx);
            }
            None if std::mem::take(&mut self.marks_command) => self.mark_ranges(Vec::new(), cx),
            None => {}
        }
        self.preview_command(cx);
    }

    /// `setHint`: tells once in a list, and only a few times, that another dot leaves only commands.
    pub(super) fn show_filter_hint(&mut self, cx: &mut Context<Self>) {
        let filters = self.filters_commands();
        let Some(session) = self.completion_session() else { return };
        let is_first = !std::mem::replace(&mut session.hinted, true) && filters && !session.offered.commands.is_empty();
        let Some(invocation) = session.invocation.clone().filter(|typed| is_first && typed.range.len() == 1) else { return };
        if self.count_hints(invocation.range.end) == 0 && FeatureUsage::is_shown_again(FILTER_COMMANDS, MOST_FILTER_HINTS, cx) {
            let text = ActionTexts::message("messages.CodeInsightBundle", "command.completion.filter.hint", &["."], cx);
            self.add_filter_hint(invocation.range.end, format!("      {}", text.unwrap_or_default()).into(), cx);
        }
    }

    /// Nothing is selected any more.
    pub(super) fn unmark_command(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.marks_command) {
            self.mark_ranges(Vec::new(), cx);
            cx.emit(EditorEvent::PreviewCommand(None));
        }
        self.remove_filter_hint(cx);
    }

    /// Whether a problem is only of what is typed for a command (`ignoreErrorIfInRange`).
    pub(super) fn is_of_command(&self, range: &Range<usize>) -> bool {
        let typed = self.shown_completion().filter(|_| self.marks_command).and_then(|session| session.invocation.as_ref());
        typed.is_some_and(|typed| range.start <= typed.range.end && typed.range.start <= range.end)
    }

    /// Tells what to show beside the list.
    fn preview_command(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.shown_completion().filter(|_| self.marks_command) else { return };
        let Some((entry, bounds)) = session.selected_item().and_then(|item| item.command.clone()).zip(session.list_bounds()) else {
            return;
        };
        let Some(without) = session.offered.without.clone() else { return };
        let preview = match &entry.command.act {
            Act::Found(index) => {
                let changed = session.offered.found.get(*index).and_then(|action| action.changed.clone());
                changed.map(|changed| CommandPreview::Changed { of: without, changed, unchanged: None })
            }
            Act::Format(range) => {
                let (provider, range) = (self.command_provider.clone(), range.clone());
                let (text, start) = (without.clone(), session.offered.place.map_or(0, |(start, _)| start));
                let changed = move |cx: &mut App| {
                    let asked = provider.as_ref().and_then(|provider| provider.formatted(text.clone(), start, range.clone(), cx));
                    asked.unwrap_or_else(|| gpui::Task::ready(None))
                };
                // CodeInsightBundle `command.completion.reformat.nothing`.
                let unchanged = ActionTexts::message("messages.CodeInsightBundle", "command.completion.reformat.nothing", &[], cx);
                Some(CommandPreview::Changed { of: without, changed: Rc::new(changed), unchanged })
            }
            Act::Perform("CopyReference", _) if let Some(name) = &entry.command.target => {
                let name = without.text(name.start, name.end);
                let key = "command.completion.copy.reference.description";
                let text = ActionTexts::message("messages.CodeInsightBundle", key, &[&name], cx);
                text.map(|text| CommandPreview::Text(sentence(&text).into()))
            }
            Act::Perform(id, _) => ActionTexts::description(id, cx).map(|text| CommandPreview::Text(sentence(&text).into())),
            act => {
                let (act, of) = (act.clone(), without.clone());
                let changed = move |_: &mut App| gpui::Task::ready(after(&of, &act));
                Some(CommandPreview::Changed { of: without, changed: Rc::new(changed), unchanged: None })
            }
        };
        let key = entry.command.name.clone().into();
        cx.emit(EditorEvent::PreviewCommand(Some((key, preview, bounds))));
    }

    /// `CommandInsertHandler.handleInsert`: what is typed goes, then it is done.
    pub(super) fn choose_command(
        &mut self,
        entry: Rc<Entry>,
        invocation: Option<Invocation>,
        Offered { found, .. }: Offered,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(invocation) = invocation else { return };
        self.anchor = None;
        self.secondary.clear();
        self.edit(invocation.range.start, invocation.range.end, "", false, cx);
        // What the command changes is undone together with that.
        let changes_text = match entry.command.act {
            Act::Perform(id, _) => CHANGE_TEXT.contains(&id),
            _ => true,
        };
        self.joins_step = changes_text.then_some(self.undo.len());
        // The servers hear of the change first.
        cx.spawn_in(window, async move |this, cx| {
            this.update_in(cx, |this, window, cx| this.do_command(&entry.command.act, &found, window, cx)).ok();
        })
        .detach();
    }

    /// Redo puts the caret where it is now.
    fn keep_caret_in_step(&mut self) {
        if let Some(step) = self.undo.last_mut() {
            step.after = Some(caret_state::CaretState::at(self.caret));
        }
    }

    fn do_command(&mut self, act: &Act, found: &[ContextAction], window: &mut Window, cx: &mut Context<Self>) {
        let select = |this: &mut Self, range: &Range<usize>, cx: &mut Context<Self>| {
            this.anchor = (!range.is_empty()).then(|| this.position_of(range.start));
            this.move_caret(this.position_of(range.end), cx);
        };
        let caret = self.caret;
        match act {
            Act::Perform(id, range) => {
                // `RenameElement` and others are asked for what is at the caret.
                select(self, range, cx);
                window.dispatch_action(Box::new(PerformAction { id: (*id).into() }), cx);
            }
            Act::Format(range) => {
                let Some(provider) = self.refactoring.clone() else { return };
                // Without that the whole file is.
                let formats_parts = self.command_provider.as_ref().is_some_and(|provider| provider.formats_parts(cx));
                let (range, editor) = (formats_parts.then(|| range.clone()), cx.entity());
                window.defer(cx, move |window, cx| {
                    editor.update(cx, |this, cx| select_only(this, range, caret, cx));
                    // It reads the selection at once.
                    provider.refactor("ReformatCode", editor.clone(), window, cx);
                    editor.update(cx, |this, cx| select_only(this, None, caret, cx));
                });
            }
            Act::CommentBlock(range) | Act::CommentLines(range) => {
                select(self, range, cx);
                let length = self.document.len_chars();
                self.toggle_comments(matches!(act, Act::CommentLines(_)), false, cx);
                self.anchor = None;
                if matches!(act, Act::CommentBlock(_)) {
                    // The caret is a marker at the code's end: the comment's end comes after it.
                    let suffix =
                        self.document.syntax().and_then(|syntax| syntax.language().typing().block_comment).map_or(0, |(_, end)| end.len());
                    let added = (self.document.len_chars() - length.min(self.document.len_chars())).saturating_sub(suffix);
                    let removed = length.saturating_sub(self.document.len_chars());
                    self.caret = self.position_of(range.end + added - removed);
                    self.keep_caret_in_step();
                }
                cx.notify();
            }
            Act::Surround(with) => self.surround(with, cx),
            Act::Delete(range) => {
                let range = range_to_delete(&self.document, range);
                self.edit(range.start, range.end, "", false, cx);
                // Reformatting its place leaves the caret at the text there.
                let line = self.document.line(self.caret.line);
                if self.caret.column == 0 && !line.trim().is_empty() {
                    let column = line.chars().take_while(|character| character.is_whitespace()).count();
                    self.move_caret(Position { column, ..self.caret }, cx);
                    self.keep_caret_in_step();
                }
            }
            Act::Found(index) => {
                if let Some(run) = found.get(*index).map(|action| action.run.clone()) {
                    window.defer(cx, move |window, cx| run(window, cx));
                }
            }
        }
    }
}

/// Selects something for an action, or puts the caret back.
fn select_only(editor: &mut Editor, range: Option<Range<usize>>, caret: Position, cx: &mut Context<Editor>) {
    editor.anchor = range.as_ref().map(|range| editor.position_of(range.start));
    editor.caret = range.map_or(caret, |range| editor.position_of(range.end));
    cx.notify();
}

/// `ActionCompletionCommand.getPreview`: a description ends with a period.
fn sentence(text: &str) -> String {
    if text.ends_with('.') { text.to_owned() } else { format!("{text}.") }
}

/// The name of a command in the list, for tests.
#[cfg(test)]
pub(super) fn listed(command: Command, tag: usize) -> Rc<Entry> {
    let tags = command.tags();
    debug_assert_eq!(tags[0], crate::command_completion::shown_name(&command.name));
    Rc::new(Entry { command, tags, tag })
}
