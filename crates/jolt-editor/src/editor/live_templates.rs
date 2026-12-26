// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/template/impl/TemplateManagerImpl.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/impl/ListTemplatesHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/impl/LiveTemplateCompletionContributor.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/impl/LiveTemplateLookupElement.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/impl/LiveTemplateDocumentationProvider.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/impl/InvokeTemplateAction.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/impl/SurroundWithTemplateHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/actions/SaveAsTemplateAction.java

//! Live templates in an editor: expanding what is typed, picking one from a list, and putting one around a selection.

use std::ops::Range;

use jolt_ui::documentation_pane::Documentation;

use super::carets::Change;
use super::completion::{CompletionDetails, CompletionItem};
use super::snippet::Snippet;
use super::*;
use crate::live_templates::{
    self, ExpandKey, LiveTemplate, LiveTemplates, Spot, Surroundings, Typed, applicable, applicable_around, around,
};
use crate::settings::SmartKeysSettings;
use crate::statement_moving::PARSE_BUDGET;

/// `CodeInsightBundle`'s texts.
const NONE_DEFINED: &str = "No templates defined in this context";

/// A template in a list, with the argument that is typed after its key.
#[derive(Clone)]
pub struct TemplateItem {
    pub(super) template: Rc<LiveTemplate>,
    argument: Option<String>,
}

/// A template as something to insert, `typed` characters of which are there.
fn item(template: &LiveTemplate, typed: usize, argument: Option<String>) -> CompletionItem {
    let template = Rc::new(template.clone());
    let key = SharedString::from(&template.key);
    // `generateDoc`.
    let documentation =
        Documentation { definition: Some(template.text.clone()), description: template.description.clone(), ..Documentation::default() };
    CompletionItem {
        text: key.clone(),
        tail: "".into(),
        type_text: template.description.clone().into(),
        icon: Some(jolt_ui::icons::nodes::TEMPLATE.into()),
        bold: false,
        strikeout: false,
        match_text: key.clone(),
        sort_text: None,
        before: Some(typed),
        after: (0, 0),
        insert: key,
        is_snippet: false,
        is_callable: false,
        is_word: false,
        template: Some(TemplateItem { template, argument }),
        postfix: None,
        command: None,
        details: Rc::new(move |_| {
            let documentation = Some(documentation.clone());
            Some(gpui::Task::ready(CompletionDetails { documentation, ..CompletionDetails::default() }))
        }),
    }
}

/// A template for the text of a range.
struct Placed {
    template: LiveTemplate,
    range: Range<usize>,
    argument: Option<String>,
}

/// A change of a document that others were made to before or since.
struct Done {
    change: Change,
    /// Where it starts now.
    at: usize,
}

impl Done {
    fn growth(&self) -> isize {
        self.change.text.chars().count() as isize - self.change.range.len() as isize
    }

    /// Makes a change of the text as it is now.
    fn add(done: &mut Vec<Self>, now: &mut Document, range: Range<usize>, text: String, caret: Option<usize>) {
        let index = done.iter().position(|done| done.at >= range.start).unwrap_or(done.len());
        let grown: isize = done[..index].iter().map(Self::growth).sum();
        now.replace(range.start, range.end, &text);
        let was = |at: usize| at.saturating_add_signed(-grown);
        let new = Self { at: range.start, change: Change { range: was(range.start)..was(range.end), text, caret, selects: None } };
        let growth = new.growth();
        done[index..].iter_mut().for_each(|done| done.at = done.at.saturating_add_signed(growth));
        done.insert(index, new);
    }
}

pub(super) fn text_before(doc: &Document, caret: usize) -> Vec<char> {
    // A key is short.
    doc.text(caret.saturating_sub(200), caret).chars().collect()
}

/// `prepareTemplate`: what a key expands at a place of a document.
fn typed_at<'a>(doc: &Document, caret: usize, key: ExpandKey, cx: &'a App) -> Vec<Typed<'a>> {
    let text = text_before(doc, caret);
    let first = caret - text.len();
    let mut found = LiveTemplates::get(cx).typed(&text, key, |template, start| {
        // Its key and what comes after it is gone then.
        applicable(doc, first + start..caret).iter().any(|context| template.is_enabled(context))
    });
    found.iter_mut().for_each(|typed| typed.range = typed.range.start + first..caret);
    found
}

/// Where the caret is once all of a template is written.
fn end_of(expanded: &live_templates::Expanded) -> usize {
    let end = expanded.spots.iter().find(|(spot, _)| *spot == Spot::End).map(|(_, place)| place.start);
    end.unwrap_or_else(|| expanded.text.chars().count())
}

impl TemplateItem {
    /// What it is compared to in a list of templates: its key, or something in its description.
    pub(super) fn matches(&self, typed: &str) -> bool {
        let typed = typed.to_lowercase();
        [&self.template.key, &self.template.description].iter().any(|text| text.to_lowercase().contains(&typed))
    }

    /// The key that chooses it from a list.
    pub(super) fn key(&self, cx: &App) -> ExpandKey {
        LiveTemplates::get(cx).key_of(&self.template)
    }
}

impl Editor {
    /// The templates that apply where the word before the caret starts.
    fn applying_templates<'a>(&self, caret: usize, cx: &'a App) -> Vec<&'a LiveTemplate> {
        if self.one_line || self.viewer {
            return Vec::new();
        }
        let word = text_before(&self.document, caret).iter().rev().take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '$')).count();
        LiveTemplates::get(cx).applying(&applicable(&self.document, caret - word..caret), false)
    }

    /// `prepareTemplate`: what a key expands at the caret.
    fn typed_templates<'a>(&self, key: ExpandKey, cx: &'a App) -> Vec<Typed<'a>> {
        // `isToProcessTab`.
        let is_apart = !self.templates.is_empty() && !self.is_in_variable();
        if self.has_selection() || self.viewer || self.one_line || is_apart || self.document.is_template() {
            return Vec::new();
        }
        typed_at(&self.document, self.caret_offset(), key, cx)
    }

    fn has_typed_template(&self, cx: &App) -> bool {
        !self.typed_templates(ExpandKey::Tab, cx).is_empty() || self.typed_postfix(ExpandKey::Tab, cx).is_some()
    }

    /// `hasTemplatePrefix`: whether a key expands the one template that is typed, though suggestions show.
    pub(super) fn is_template_typed(&self, key: ExpandKey, cx: &App) -> bool {
        match &self.typed_templates(key, cx)[..] {
            [] => self.typed_postfix(key, cx).is_some(),
            [typed] => typed.argument.is_none(),
            _ => false,
        }
    }

    /// `startTemplate`: expands what is typed, or lists the templates it can be; whether there is any.
    pub(super) fn expand_typed(&mut self, key: ExpandKey, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let id = if key == ExpandKey::Tab { "ExpandLiveTemplateByTab" } else { "ExpandLiveTemplateCustom" };
        let before = self.rename_command(undoing::name_of_action(id, cx));
        let expands = self.expand_what_is_typed(key, window, cx);
        if !expands {
            self.rename_command(before);
        }
        expands
    }

    fn expand_what_is_typed(&mut self, key: ExpandKey, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.secondary.is_empty() {
            return self.expand_at_carets(key, cx);
        }
        let found = self.typed_templates(key, cx);
        match &found[..] {
            [] => return self.expand_typed_postfix(key, cx),
            [typed] => {
                let (template, range, argument) = (typed.template.clone(), typed.range.clone(), typed.argument.clone());
                self.close_completion(cx);
                self.expand_template(&template, range, argument.as_deref(), cx);
            }
            several => {
                let items = several.iter().map(|typed| item(typed.template, typed.range.len(), typed.argument.clone())).collect();
                self.offer_templates(items, window, cx);
            }
        }
        true
    }

    /// Expands what is typed at each caret; whether that is a template at any.
    fn expand_at_carets(&mut self, key: ExpandKey, cx: &mut Context<Self>) -> bool {
        if self.has_selection() || self.viewer || self.one_line {
            return false;
        }
        let typed = |doc: &Document, caret: usize| match &typed_at(doc, caret, key, cx)[..] {
            [typed] => Some(Placed { template: typed.template.clone(), range: typed.range.clone(), argument: typed.argument.clone() }),
            _ => None,
        };
        let changes = self.expand_each(typed, cx);
        let is_any = changes.iter().any(|change| !change.text.is_empty());
        if is_any {
            self.close_completion(cx);
            self.replace_at_carets(changes, false, cx);
        }
        is_any
    }

    /// The changes that expand a template at each caret, one after the other as each can change what the text at the next is.
    /// Each caret stays at its template's first variable (`isInteractiveModeSupported`).
    fn expand_each(&self, placed: impl Fn(&Document, usize) -> Option<Placed>, cx: &App) -> Vec<Change> {
        let settings = SmartKeysSettings::get(cx);
        let clipboard = jolt_ui::clipboard::read(cx).unwrap_or_default();
        let mut carets: Vec<_> = self.carets().iter().map(|caret| self.char_index(caret.caret)).collect();
        carets.sort_unstable();
        let mut now = Document::clone(&self.document);
        let mut done: Vec<Done> = Vec::new();
        for caret in carets {
            let moved: isize = done.iter().map(Done::growth).sum();
            let at = caret.saturating_add_signed(moved);
            let expanded = placed(&now, at).map(|Placed { template, range, argument }| {
                let around = Surroundings { clipboard: clipboard.clone(), ..around(&now, range.clone()) };
                (live_templates::expand(&template, &now, range.clone(), argument.as_deref(), around, settings), range)
            });
            let Some((expanded, range)) = expanded else {
                Done::add(&mut done, &mut now, at..at, String::new(), Some(0));
                continue;
            };
            let stop = expanded.first_stop().unwrap_or_else(|| end_of(&expanded));
            Done::add(&mut done, &mut now, range, expanded.text, Some(stop));
            // What comes before it, last.
            let mut edits = expanded.edits;
            edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
            for (range, text) in edits {
                Done::add(&mut done, &mut now, range, text, None);
            }
            now.parse(Some(PARSE_BUDGET));
        }
        done.into_iter().map(|done| done.change).collect()
    }

    /// The keys and actions that expand; whether the action was one that did.
    pub(super) fn expanding_action(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match id {
            "EditorTab" => self.expand_typed(ExpandKey::Tab, window, cx),
            "EditorEnter" => self.expand_typed(ExpandKey::Enter, window, cx),
            "ExpandLiveTemplateByTab" | "ExpandLiveTemplateCustom" => {
                let key = if id.ends_with("Custom") { ExpandKey::Custom } else { ExpandKey::Tab };
                if !self.expand_typed(key, window, cx) {
                    // The key's next action (`isEnabledForCaret`).
                    cx.propagate();
                }
                true
            }
            // What is typed in a template's place is expanded first.
            "NextTemplateVariable" | "PreviousTemplateVariable" if !self.is_in_variable() || self.has_typed_template(cx) => {
                cx.propagate();
                true
            }
            "InsertLiveTemplate" => {
                self.list_templates(window, cx);
                true
            }
            _ => false,
        }
    }

    /// `ListTemplatesHandler`: the templates that start as what is typed, or else all.
    pub(super) fn list_templates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_completion(cx);
        self.fill_virtual_space(false, cx);
        let caret = self.caret_offset();
        let applying = self.applying_templates(caret, cx);
        let mut found = LiveTemplates::begun(&text_before(&self.document, caret), applying.clone(), true);
        if found.is_empty() {
            found = applying.into_iter().map(|template| (template, 0)).collect();
            found.sort_by_key(|(template, _)| live_templates::sort_key(template));
        }
        if found.is_empty() {
            return self.error_hint(NONE_DEFINED, cx);
        }
        let items = found.into_iter().map(|(template, typed)| item(template, typed, None)).collect();
        self.offer_templates(items, window, cx);
    }

    /// The templates among the suggestions at a place. `explicit` tells that the user asks.
    pub(super) fn suggested_templates(&self, caret: usize, explicit: bool, cx: &App) -> Vec<CompletionItem> {
        let templates = LiveTemplates::get(cx);
        let text = text_before(&self.document, caret);
        // Looked for before where they apply, which takes longer.
        if LiveTemplates::begun(&text, templates.all.iter().collect(), false).is_empty() {
            return Vec::new();
        }
        let found = LiveTemplates::begun(&text, self.applying_templates(caret, cx), false).into_iter();
        let found = found.filter(|(template, _)| explicit || templates.key_of(template) != ExpandKey::None);
        found.map(|(template, typed)| item(template, typed, None)).collect()
    }

    pub(super) fn expand_item(&mut self, chosen: &TemplateItem, typed: Range<usize>, cx: &mut Context<Self>) {
        self.expand_template(&chosen.template, typed, chosen.argument.as_deref(), cx);
    }

    /// `startTemplateWithPrefix`: a template in place of its key, at each caret where that is typed.
    fn expand_template(&mut self, template: &LiveTemplate, range: Range<usize>, argument: Option<&str>, cx: &mut Context<Self>) {
        if self.secondary.is_empty() {
            return self.put_template(template, range, argument, false, cx);
        }
        let typed = self.document.text(range.start, range.end);
        let placed = |doc: &Document, end: usize| {
            let start = end.checked_sub(range.len()).filter(|start| doc.text(*start, end) == typed)?;
            Some(Placed { template: template.clone(), range: start..end, argument: argument.map(str::to_owned) })
        };
        let changes = self.expand_each(placed, cx);
        self.replace_at_carets(changes, false, cx);
    }

    /// Puts a template in place of a range, and goes through its variables.
    pub(super) fn put_template(
        &mut self,
        template: &LiveTemplate,
        range: Range<usize>,
        argument: Option<&str>,
        surrounds: bool,
        cx: &mut Context<Self>,
    ) {
        self.put_template_with(template, range, argument, surrounds, None, cx);
    }

    /// The same with an edit before it.
    pub(super) fn put_template_with(
        &mut self,
        template: &LiveTemplate,
        range: Range<usize>,
        argument: Option<&str>,
        surrounds: bool,
        edit: Option<(Range<usize>, String)>,
        cx: &mut Context<Self>,
    ) {
        let settings = SmartKeysSettings::get(cx);
        let mut around = around(&self.document, range.clone());
        around.selection = surrounds.then(|| self.document.text(range.start, range.end));
        around.clipboard = jolt_ui::clipboard::read(cx).unwrap_or_default();
        let expanded = live_templates::expand(template, &self.document, range.clone(), argument, around, settings);
        let end = end_of(&expanded);
        let edits = expanded.edits.iter().chain(&edit);
        let mut changes: Vec<_> =
            edits.map(|(range, text)| Change { range: range.clone(), text: text.clone(), caret: None, selects: None }).collect();
        changes.push(Change { range, text: expanded.text.clone(), caret: Some(end), selects: None });
        changes.sort_by_key(|change| (change.range.start, change.range.end));
        self.anchor = None;
        self.replace_at_carets(changes, false, cx);
        self.start_template(self.caret_offset() - end, &Snippet::from(expanded), cx);
        cx.notify();
    }

    /// The templates that can go around the selection (`SurroundWithTemplateHandler.createActionGroup`).
    pub fn templates_around(&self, cx: &App) -> Vec<LiveTemplate> {
        if self.one_line || self.viewer {
            return Vec::new();
        }
        let start = match self.selected_line() {
            Some(range) => range.start,
            None => self.trimmed_selection().start,
        };
        LiveTemplates::get(cx).applying(&applicable_around(&self.document, start), true).into_iter().cloned().collect()
    }

    /// The selection as a new template, which applies where the selection is (`SaveAsTemplateAction`).
    pub fn template_of_selection(&self) -> Option<LiveTemplate> {
        let (start, end) = self.has_selection().then(|| self.selected_chars())?;
        let mut template = LiveTemplate::new("", "", "", "");
        template.set_text(live_templates::with_full_names(&self.document, start..end).trim().to_owned());
        template.reformats = true;
        let applies = applicable(&self.document, start..end);
        for context in live_templates::context_types() {
            template.set_enabled(context.id, applies.contains(&context.id));
        }
        Some(template)
    }

    /// The text of the caret's line without the blanks around it, if nothing is selected.
    pub(super) fn selected_line(&self) -> Option<Range<usize>> {
        let line = self.caret.line;
        let text = self.document.line(line);
        let blanks = text.chars().count() - text.trim_start().chars().count();
        let start = self.document.char_index(line, 0);
        (!self.has_selection()).then(|| start + blanks..start + text.trim_end().chars().count().max(blanks))
    }

    /// The selection from its first character that isn't blank, without the break of its last line if that is whole.
    fn trimmed_selection(&self) -> Range<usize> {
        let (start, end) = self.selected_chars();
        let line = self.position_of(start);
        let line_end = self.document.char_index(line.line, self.document.line_len(line.line));
        let blanks = self.document.text(start, end.min(line_end)).chars().take_while(|c| matches!(c, ' ' | '\t')).count();
        let last = if self.position_of(end).column == 0 { end.saturating_sub(1) } else { end };
        if start + blanks < line_end.min(last) { start + blanks..last } else { start..end }
    }

    /// `performInCommand`: a template around the selection, or the text of the caret's line.
    pub fn surround_with_template(&mut self, template: &LiveTemplate, cx: &mut Context<Self>) {
        self.mark_ranges(Vec::new(), cx);
        let whole = self.selected_chars();
        let range = match self.selected_line() {
            Some(range) => range,
            None if template.reformats => self.trimmed_selection(),
            None => whole.0..whole.1,
        };
        self.secondary.clear();
        // AnalysisBundle `insert.code.template.command`.
        self.in_named_command(Some("Insert Code Template".into()), |this| this.put_template(template, range, None, true, cx));
    }
}
