// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/generation/surroundWith/SurroundWithHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/impl/SurroundWithTemplateHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/impl/InvokeTemplateAction.java

//! Surround With: a list of what can go around the selection or the caret's line, with what each would make of the text.

use std::path::PathBuf;
use std::rc::Rc;

use gpui::{App, Context, Entity, Task, Window};
use jolt_editor::live_templates::{LiveTemplate, LiveTemplates};
use jolt_editor::{ContextAction, Editor, EditorEvent};
use jolt_ui::list_popup::{InlineButton, ListEntry, ListItem, ListStyle};
use jolt_ui::popup_menu::ActionTexts;

use crate::editor_area::EditorArea;

pub(crate) const ACTION: &str = "SurroundWith";
pub(crate) const TEMPLATES: &str = "SurroundWithLiveTemplate";

/// `LangBundle`'s `hint.text.couldn.t.find.surround`.
const NOTHING: &str = "Couldn't find Surround With variants applicable to the current context";

/// The digits from 1 on, then 0, then the letters.
fn mnemonic(index: usize) -> char {
    let signs = b"1234567890ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    signs.get(index).map_or(' ', |sign| char::from(*sign))
}

/// `InvokeTemplateAction`: a template as an entry, chosen by the first letter of its key that is free.
fn template_item(index: usize, template: &LiveTemplate, used: &mut Vec<char>) -> ListItem {
    let free = template.key.chars().find(|c| !used.contains(&c.to_ascii_uppercase()));
    used.extend(free.map(|c| c.to_ascii_uppercase()));
    let key = if free.is_some() { template.key.clone() } else { format!("{} ", template.key) };
    let described = if template.description.trim().is_empty() { String::new() } else { format!(". {}", template.description) };
    let item = ListItem::new(index.to_string(), key + &described);
    free.into_iter().fold(item, |item, free| item.mnemonic(free))
}

/// A template's entry with its actions, and what those do, their IDs being their places in `actions`.
fn add_template(
    editor: &Entity<Editor>,
    template: LiveTemplate,
    used: &mut Vec<char>,
    entries: &mut Vec<ListEntry>,
    actions: &mut Vec<ContextAction>,
    cx: &App,
) {
    let index = actions.len();
    let more = LiveTemplates::actions(&template, cx).into_iter().enumerate();
    let more = more.map(|(action, look)| {
        let item = ListItem::new((index + 1 + action).to_string(), look.text).icon(look.icon);
        ListEntry::Item(item)
    });
    let mut item = template_item(index, &template, used);
    item.buttons = vec![InlineButton::more(more.collect(), cx)];
    entries.push(ListEntry::Item(item));
    actions.push(template_action(editor, template.clone()));
    for action in 0..2 {
        let (editor, template) = (editor.clone(), template.clone());
        let run = Rc::new(move |_: &mut Window, cx: &mut App| {
            if action == 0 {
                editor.update(cx, |_, cx| cx.emit(EditorEvent::EditLiveTemplate(Rc::new(template.clone()))));
            } else {
                LiveTemplates::turn_off(&template, cx);
            }
        });
        actions.push(ContextAction { text: "".into(), fixes: None, run, changed: None });
    }
}

fn template_action(editor: &Entity<Editor>, template: LiveTemplate) -> ContextAction {
    let weak = editor.downgrade();
    let run = move |_: &mut Window, cx: &mut App| {
        weak.update(cx, |editor, cx| editor.surround_with_template(&template, cx)).ok();
    };
    ContextAction { text: "".into(), fixes: None, run: Rc::new(run), changed: None }
}

/// `SurroundWithTemplateHandler`: the live templates that can go around the selection.
pub(crate) fn show_templates(
    area: &mut EditorArea,
    editor: &Entity<Editor>,
    path: PathBuf,
    window: &mut Window,
    cx: &mut Context<EditorArea>,
) {
    let found = editor.read(cx).templates_around(cx);
    if found.is_empty() {
        let nothing = ActionTexts::message("messages.CodeInsightBundle", "templates.surround.no.defined", &[], cx).unwrap_or_default();
        return editor.update(cx, |editor, cx| editor.error_hint(nothing, cx));
    }
    editor.update(cx, |editor, cx| editor.look_selected(cx));
    let (mut used, mut entries, mut actions) = (Vec::new(), Vec::new(), Vec::new());
    for template in found {
        add_template(editor, template, &mut used, &mut entries, &mut actions, cx);
    }
    show_list("templates.select.template.chooser.title", entries, actions, area, editor, path, window, cx);
}

/// Shows the list at the caret of `editor`, the file at `path`.
pub(crate) fn show(area: &mut EditorArea, editor: &Entity<Editor>, path: PathBuf, window: &mut Window, cx: &mut Context<EditorArea>) {
    let templates = editor.read(cx).templates_around(cx);
    let found = editor.update(cx, |editor, cx| {
        let found = editor.surroundings(cx);
        if found.is_empty() && templates.is_empty() {
            editor.forget_surroundings(cx);
            editor.error_hint(NOTHING, cx);
        }
        found
    });
    if found.is_empty() && templates.is_empty() {
        return;
    }
    let entries = found.iter().enumerate().map(|(index, with)| {
        let sign = mnemonic(index);
        ListEntry::Item(ListItem::new(index.to_string(), format!("{sign}. {}", with.name)).mnemonic(sign))
    });
    let mut entries: Vec<_> = entries.collect();
    let mut used: Vec<_> = (0..found.len()).map(mnemonic).collect();
    let actions = found.into_iter().map(|with| {
        let with = Rc::new(with);
        let (weak, chosen) = (editor.downgrade(), with.clone());
        let run = move |window: &mut Window, cx: &mut App| {
            let chosen = chosen.clone();
            let surround = move |editor: &mut Editor, _: &mut Window, cx: &mut gpui::Context<Editor>| editor.surround(&chosen, cx);
            weak.update(cx, |editor, cx| editor.change_with_access(surround, window, cx)).ok();
        };
        let weak = editor.downgrade();
        let changed = move |cx: &mut App| Task::ready(weak.read_with(cx, |editor, _| editor.surrounded(&with)).ok());
        ContextAction { text: "".into(), fixes: None, run: Rc::new(run), changed: Some(Rc::new(changed)) }
    });
    let mut actions: Vec<_> = actions.collect();
    if !templates.is_empty() {
        let header = ActionTexts::message("messages.IdeBundle", "action.Anonymous.text.live.templates", &[], cx).unwrap_or_default();
        entries.push(ListEntry::Header(header.into()));
        for template in templates {
            add_template(editor, template, &mut used, &mut entries, &mut actions, cx);
        }
        entries.push(ListEntry::Separator);
        let configure = ActionTexts::message("messages.ActionsBundle", "action.ConfigureTemplatesAction.text", &[], cx).unwrap_or_default();
        entries.push(ListEntry::Item(ListItem::new(actions.len().to_string(), configure)));
        let area = cx.weak_entity();
        let run = Rc::new(move |_: &mut Window, cx: &mut App| {
            area.update(cx, |area, cx| area.open_settings(jolt_settings::LIVE_TEMPLATES, cx)).ok();
        });
        actions.push(ContextAction { text: "".into(), fixes: None, run, changed: None });
    }
    show_list("surround.with.chooser.title", entries, actions, area, editor, path, window, cx);
}

#[allow(clippy::too_many_arguments)]
fn show_list(
    title: &str,
    entries: Vec<ListEntry>,
    actions: Vec<ContextAction>,
    area: &mut EditorArea,
    editor: &Entity<Editor>,
    path: PathBuf,
    window: &mut Window,
    cx: &mut Context<EditorArea>,
) {
    let (position, line_top) = {
        let editor = editor.read(cx);
        (editor.popup_position(cx), editor.popup_line_top(cx))
    };
    let title = ActionTexts::message("messages.CodeInsightBundle", title, &[], cx).map(Into::into);
    let on_close = |editor: &Entity<Editor>, cx: &mut App| editor.update(cx, |editor, cx| editor.forget_surroundings(cx));
    let at = (position, Some(line_top.into()));
    area.show_with_previews(title, entries, actions, ListStyle::default(), at, (editor.clone(), path), on_close, window, cx);
}
