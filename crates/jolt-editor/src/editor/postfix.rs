// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/template/postfix/templates/PostfixLiveTemplate.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/postfix/templates/PostfixTemplatesUtils.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/postfix/templates/ExpressionSelectorModExpander.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/postfix/completion/PostfixTemplateLookupElement.java
// - platform/lang-impl/src/com/intellij/codeInsight/completion/GroupCompletionLookupArrangerImpl.java

//! Postfix templates in an editor: expanding what is typed or chosen, and which of several expressions it is for.

use std::ops::Range;

use jolt_syntax::Candidate;
use jolt_ui::documentation_pane::Documentation;
use jolt_ui::popup_menu::ActionTexts;

use super::completion::{Arranged, CompletionDetails, CompletionItem, Groups, Session};
use super::live_templates::text_before;
use super::*;
use crate::live_templates::ExpandKey;
use crate::postfix::{Form, PostfixSettings, Site, is_supported, key_before};
use crate::settings::CompletionSettings;

/// `CodeInsightBundle`'s `error.hint.can.t.expand.postfix.template`.
const CANNOT_EXPAND: &str = "Can't expand postfix template";
/// Its `command.completion.title`.
const GROUP: &str = "Commands";

/// Expressions of which one is to be chosen for a template.
#[derive(Clone)]
pub struct Expressions {
    form: Rc<Form>,
    site: Rc<Site>,
    candidates: Vec<Candidate>,
}

impl Expressions {
    pub fn texts(&self) -> impl Iterator<Item = String> {
        self.candidates.iter().map(|candidate| self.site.text(candidate.range.clone()))
    }
}

fn item(form: Rc<Form>, typed: usize) -> CompletionItem {
    let documentation = Documentation {
        definition: Some(form.example.to_string()).filter(|example| !example.is_empty()),
        description: String::new(),
        ..Documentation::default()
    };
    CompletionItem {
        text: form.key.to_string().into(),
        tail: "".into(),
        type_text: form.example.to_string().into(),
        icon: Some(jolt_ui::icons::nodes::TEMPLATE.into()),
        bold: false,
        strikeout: false,
        match_text: form.key.to_string().into(),
        sort_text: None,
        before: Some(typed),
        after: (0, 0),
        insert: form.key.to_string().into(),
        is_snippet: false,
        is_callable: false,
        is_word: false,
        template: None,
        postfix: Some(form),
        command: None,
        details: Rc::new(move |_| {
            let documentation = Some(documentation.clone());
            Some(gpui::Task::ready(CompletionDetails { documentation, ..CompletionDetails::default() }))
        }),
    }
}

impl Editor {
    /// Whether what is after a dot can be one.
    pub(super) fn has_postfixes(&self, cx: &App) -> bool {
        let settings = PostfixSettings::get(cx);
        settings.enabled && settings.in_completion && !self.one_line && !self.viewer && is_supported(&self.document)
    }

    /// The key at the caret, with its dot, if anything can be before it.
    fn postfix_key(&self, cx: &App) -> Option<(Range<usize>, String)> {
        // `supportsMultiCaret`.
        let is_apart = self.one_line || self.viewer || self.has_selection() || !self.secondary.is_empty() || self.document.is_template();
        if is_apart || !PostfixSettings::get(cx).enabled {
            return None;
        }
        let caret = self.caret_offset();
        let (length, key) = key_before(&text_before(&self.document, caret))?;
        Some((caret - length..caret, key))
    }

    /// The template that a key expands at the caret.
    pub(super) fn typed_postfix(&self, key: ExpandKey, cx: &App) -> Option<(Rc<Form>, Range<usize>)> {
        let settings = PostfixSettings::get(cx);
        if settings.expands_with != key {
            return None;
        }
        let (range, typed) = self.postfix_key(cx)?;
        let found = Site::new(&self.document, range.clone())?.templates(true, &settings);
        // Several can have one key: those that surely fit come first.
        let same: Vec<_> = found.into_iter().filter(|found| found.form.key == typed).collect();
        let found = same.iter().find(|found| found.is_certain).or(same.first())?;
        Some((found.form.clone(), range))
    }

    pub(super) fn expand_typed_postfix(&mut self, key: ExpandKey, cx: &mut Context<Self>) -> bool {
        let Some((form, range)) = self.typed_postfix(key, cx) else { return false };
        self.close_completion(cx);
        self.expand_postfix_at(&form, range, cx);
        true
    }

    /// The templates among the suggestions at a place.
    pub(super) fn suggested_postfixes(&self, caret: usize, cx: &App) -> Vec<CompletionItem> {
        if !self.has_postfixes(cx) || caret != self.caret_offset() {
            return Vec::new();
        }
        // After two dots, commands and they are wanted.
        let invocation = self.command_invocation(cx).filter(|invocation| invocation.dots == 2);
        let key = invocation.map(|invocation| {
            let typed = invocation.typed();
            (invocation.range, self.document.text(typed.start, typed.end))
        });
        let Some((range, typed)) = key.or_else(|| self.postfix_key(cx)) else { return Vec::new() };
        // The digits after a number's point.
        let is_number = typed.is_empty() && self.document.rope().get_char(range.start.wrapping_sub(1)).is_some_and(|c| c.is_ascii_digit());
        let word_start = self.identifier_start(range.start);
        if is_number && self.document.rope().get_char(word_start).is_some_and(|c| c.is_ascii_digit()) {
            return Vec::new();
        }
        // The one without a dot of its own isn't after two of them.
        let is_second = range.len() > 1 + typed.chars().count();
        let found = Site::new(&self.document, range).map(|site| site.templates(false, &PostfixSettings::get(cx)));
        let typed = typed.chars().count();
        let found = found.into_iter().flatten().filter(|found| !is_second || found.form.key != "!");
        found.map(|found| item(found.form, typed)).collect()
    }

    /// Whether the language's server suggests its own.
    pub(super) fn has_server_postfixes(&self) -> bool {
        self.document.syntax().is_some_and(|syntax| matches!(syntax.language().name, "rust" | "go"))
    }

    /// Where the group of them and of the commands starts in the list, and its title (`computeGroupSeparators`). One that is what is typed is among
    /// the others (`supportCustomCaches`).
    pub(super) fn header_of(
        &self,
        session: &Session,
        arranged: &Arranged,
        settings: &CompletionSettings,
        cx: &App,
    ) -> Option<(usize, SharedString)> {
        if settings.sort_by_name {
            return None;
        }
        let groups = Groups::get(cx);
        let is_grouped = |index: &usize| {
            let item = &session.list.items[*index];
            let typed = self.typed_for(session, item).map(|range| self.document.text(range.start, range.end));
            let is_after_two = item.postfix.is_some() && self.wants_only_commands(session);
            item.is_grouped(groups) && (is_after_two || typed.is_none_or(|typed| !item.is_typed(&typed).1))
        };
        let count = arranged.items.iter().rev().take_while(|index| is_grouped(index)).count();
        (count > 0).then(|| (arranged.items.len() - count, GROUP.into()))
    }

    /// `PostfixTemplateLookupElement.handleInsert`: a template chosen from the list, `typed` being its key.
    pub(super) fn expand_postfix(&mut self, form: &Rc<Form>, typed: Range<usize>, cx: &mut Context<Self>) {
        self.secondary.clear();
        let mut start = typed.start;
        while start > 0 && typed.start - start < 2 && self.document.rope().get_char(start - 1) == Some('.') {
            start -= 1;
        }
        self.expand_postfix_at(form, start..typed.end, cx);
    }

    /// `expandTemplate`.
    fn expand_postfix_at(&mut self, form: &Rc<Form>, key: Range<usize>, cx: &mut Context<Self>) {
        let settings = PostfixSettings::get(cx);
        let site = Site::new(&self.document, key.clone());
        let found = site.as_ref().and_then(|site| site.templates(true, &settings).into_iter().find(|found| found.form == *form));
        let Some((site, found)) = site.zip(found) else { return self.error_hint(CANNOT_EXPAND, cx) };
        if found.candidates.len() < 2 {
            return self.put_postfix(&site, form, found.candidates.first(), cx);
        }
        // The key goes, then one is chosen.
        self.anchor = None;
        self.edit(key.start, key.end, "", false, cx);
        if let Some(site) = Site::new(&self.document, key.start..key.start) {
            let candidates = found.candidates;
            cx.emit(EditorEvent::ChooseExpression(Expressions { form: form.clone(), site: Rc::new(site), candidates }));
        }
    }

    fn put_postfix(&mut self, site: &Site, form: &Rc<Form>, candidate: Option<&Candidate>, cx: &mut Context<Self>) {
        match site.expansion(form, candidate) {
            Some((template, range)) => self.put_template_with(&template, range, None, false, site.import(form), cx),
            None => self.error_hint(CANNOT_EXPAND, cx),
        }
    }

    /// Highlights one of the expressions to choose from, or none.
    pub fn show_expression(&mut self, of: &Expressions, index: Option<usize>, cx: &mut Context<Self>) {
        let candidate = index.and_then(|index| of.candidates.get(index));
        self.mark_ranges(candidate.map(|candidate| (candidate.range.clone(), "SEARCH_RESULT_ATTRIBUTES")).into_iter().collect(), cx);
    }

    /// Expands the template for one of them.
    pub fn choose_expression(&mut self, of: &Expressions, index: usize, cx: &mut Context<Self>) {
        self.mark_ranges(Vec::new(), cx);
        if let Some(candidate) = of.candidates.get(index) {
            let name = ActionTexts::message("messages.CodeInsightBundle", "command.expand.postfix.template", &[], cx);
            self.in_named_command(name, |this| this.put_postfix(&of.site, &of.form, Some(candidate), cx));
        }
    }
}
