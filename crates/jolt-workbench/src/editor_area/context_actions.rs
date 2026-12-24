// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/intention/impl/ShowIntentionActionsHandler.kt
// - platform/lang-impl/src/com/intellij/codeInsight/intention/impl/IntentionListStep.java
// - platform/lang-impl/src/com/intellij/codeInsight/intention/impl/CachedIntentions.java

//! The list of what can be done at the caret (`ShowIntentionActionsAction`).

use std::rc::Rc;
use std::sync::Arc;

use jolt_editor::{CommandPreview, ContextAction, Severity};
use jolt_ui::list_popup::{ListEntry, ListItem, ListPopup, ListStyle};
use jolt_ui::popup_menu::ActionKeystrokes;

use super::*;
use crate::intention_preview::{IntentionPreview, Previewed, PreviewedList, advertisement};

const SCRATCH: &str = "Create new scratch file from selection";

impl EditorArea {
    /// `ShowIntentionActionsHandler.invoke`: once the servers have answered, unless the caret or the
    /// text has changed by then.
    pub(super) fn show_context_actions(&mut self, editor: Entity<Editor>, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        // The light bulb's.
        if let Some(actions) = editor.read(cx).known_actions() {
            return self.list_context_actions(editor, path, actions, window, cx);
        }
        let Some(asked) = editor.update(cx, |editor, cx| editor.context_actions(cx)) else {
            return self.list_context_actions(editor, path, Vec::new(), window, cx);
        };
        let state = |editor: &Entity<Editor>, cx: &App| {
            let editor = editor.read(cx);
            (editor.document().clone(), editor.caret_offset(), editor.selection())
        };
        let before = state(&editor, cx);
        cx.spawn_in(window, async move |this, cx| {
            let actions = asked.await;
            this.update_in(cx, |this, window, cx| {
                let now = state(&editor, cx);
                if Arc::ptr_eq(&now.0, &before.0) && (now.1, now.2) == (before.1, before.2) {
                    this.list_context_actions(editor, path, actions, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn list_context_actions(
        &mut self,
        editor: Entity<Editor>,
        path: PathBuf,
        mut actions: Vec<ContextAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let file = path.clone();
        if let Some(text) = editor.read(cx).selected_text() {
            let (this, editor) = (cx.weak_entity(), editor.clone());
            let run = move |window: &mut Window, cx: &mut App| {
                let made = crate::editor_actions::create_scratch(&path, &text);
                let shown = this.update(cx, |this, cx| match made {
                    Ok(file) => this.open(file, window, cx),
                    Err(error) => {
                        editor.update(cx, |editor, cx| editor.information_hint(format!("Cannot create scratch file: {error}"), cx));
                    }
                });
                shown.ok();
            };
            actions.push(ContextAction { text: SCRATCH.into(), fixes: None, run: Rc::new(run), changed: None });
        }
        if actions.is_empty() {
            return editor.update(cx, |editor, cx| {
                editor.actions_closed(cx);
                editor.information_hint("No context actions available at this location", cx);
            });
        }
        let at_bulb = editor.update(cx, |editor, cx| editor.list_actions(&actions, cx));
        let (position, above) = match at_bulb {
            Some(place) => (place, None),
            None => {
                let editor = editor.read(cx);
                (editor.popup_position(cx), Some(editor.popup_line_top(cx).into()))
            }
        };
        let style = ListStyle { choosing_action: Some("ShowIntentionActions"), speed_search: true, ..ListStyle::default() };
        let entries = entries(&actions);
        let on_close = |editor: &Entity<Editor>, cx: &mut App| editor.update(cx, |editor, cx| editor.actions_closed(cx));
        self.show_with_previews(None, entries, actions, style, (position, above), (editor, file), on_close, window, cx);
    }

    /// A list of actions with what each would change beside it (`PreviewHandler`). An entry's ID is its action's place.
    #[expect(clippy::too_many_arguments)]
    pub(crate) fn show_with_previews(
        &mut self,
        title: Option<SharedString>,
        entries: Vec<ListEntry>,
        actions: Vec<ContextAction>,
        style: ListStyle,
        (position, above): (gpui::Point<Pixels>, Option<f32>),
        (editor, file): (Entity<Editor>, PathBuf),
        on_close: impl Fn(&Entity<Editor>, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let preview: Rc<std::cell::RefCell<Option<Entity<IntentionPreview>>>> = Rc::default();
        let (selected, toggled) = (preview.clone(), preview.clone());
        let popup = cx.new(|cx| {
            let searches = style.speed_search;
            let list = ListPopup::new(title, entries, cx).with_style(style).with_ad_text(advertisement(cx));
            let list = if searches { list.with_speed_search() } else { list };
            let list = list.with_on_select(move |_, cx| {
                if let Some(preview) = selected.borrow().clone() {
                    preview.update(cx, |preview, cx| preview.update(cx));
                }
            });
            list.with_on_key(move |keystroke, cx| {
                let toggles = ActionKeystrokes::matches("QuickJavaDoc", keystroke, cx);
                if let Some(preview) = toggled.borrow().clone().filter(|_| toggles) {
                    // It reads the list.
                    cx.defer(move |cx| preview.update(cx, |preview, cx| preview.toggle(cx)));
                }
                toggles
            })
        });
        let list = popup.clone();
        let (document, shown) = (editor.read(cx).document().clone(), actions.clone());
        let choose = move |_: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| {
            if let Some(action) = id.parse::<usize>().ok().and_then(|index| actions.get(index)) {
                let run = action.run.clone();
                // It may change this view.
                window.defer(cx, move |window, cx| run(window, cx));
            }
        };
        ContextMenu::show_popup(self, |this| &mut this.context_menu, popup, position, above, choose, window, cx);
        let previewed: PreviewedList = Rc::new(move |cx| {
            let list = list.read(cx);
            let of_action = |key: SharedString| {
                let changed = shown.get(key.parse::<usize>().ok()?)?.changed.clone();
                let preview = changed.map(|changed| CommandPreview::Changed { of: document.clone(), changed, unchanged: None });
                Some(Previewed { key, preview })
            };
            (list.selected_id().and_then(|id| of_action(id.clone().into())), list.screen_bounds())
        });
        *preview.borrow_mut() = Some(cx.new(|cx| IntentionPreview::new(file, previewed, cx)));
        let editor = editor.downgrade();
        self.context_menu.on_close(move |cx| {
            if let Some(editor) = editor.upgrade() {
                on_close(&editor, cx);
            }
            if let Some(preview) = preview.take() {
                preview.update(cx, |preview, cx| preview.close(cx));
            }
        });
    }
}

/// The command selected in an editor's list of suggestions, and its preview beside that.
#[derive(Default)]
pub(super) struct PreviewedCommand {
    #[allow(clippy::type_complexity)]
    selected: Rc<std::cell::RefCell<Option<(SharedString, Option<CommandPreview>, gpui::Bounds<Pixels>)>>>,
    preview: Option<Entity<IntentionPreview>>,
}

impl PreviewedCommand {
    /// `LookupPreviewHandler`: another one is selected, or none is any more.
    pub fn show(&mut self, path: PathBuf, selected: Option<(SharedString, Option<CommandPreview>, gpui::Bounds<Pixels>)>, cx: &mut App) {
        let is_gone = selected.is_none();
        *self.selected.borrow_mut() = selected;
        match &self.preview {
            Some(preview) if is_gone => {
                preview.update(cx, |preview, cx| preview.close(cx));
                self.preview = None;
            }
            Some(preview) => preview.update(cx, |preview, cx| preview.update(cx)),
            None if is_gone => {}
            None => {
                let selected = self.selected.clone();
                let previewed: PreviewedList = Rc::new(move |_| match &*selected.borrow() {
                    Some((key, preview, list)) => (Some(Previewed { key: key.clone(), preview: preview.clone() }), Some(*list)),
                    None => (None, None),
                });
                self.preview = Some(cx.new(|cx| IntentionPreview::new(path, previewed, cx)));
            }
        }
    }

    pub fn toggle(&self, cx: &mut App) {
        if let Some(preview) = &self.preview {
            preview.update(cx, |preview, cx| preview.toggle(cx));
        }
    }
}

/// The actions by group (`IntentionGroup`), a line between groups, each with its place in `actions`
/// as its ID.
fn entries(actions: &[ContextAction]) -> Vec<ListEntry> {
    // `fillIntentionsInfoForHighlightInfo`: beside an error, the fixes of the lesser problems are in
    // its group.
    let error = actions.iter().any(|action| action.fixes == Some(Severity::Error));
    let mut entries = Vec::new();
    for (index, action) in actions.iter().enumerate() {
        if index > 0 && action.fixes.is_some() != actions[index - 1].fixes.is_some() {
            entries.push(ListEntry::Separator);
        }
        let item = ListItem::new(index.to_string(), action.text.clone());
        // `CachedIntentions.getIcon`.
        entries.push(ListEntry::Item(match action.fixes {
            Some(_) if error => item.icon("expui/codeInsight/quickfixBulb.svg"),
            Some(_) => item.icon("expui/codeInsight/intentionBulb.svg"),
            None => item,
        }));
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixes_are_a_group_with_icons() {
        let action = |fixes| ContextAction { text: "Do".into(), fixes, run: Rc::new(|_, _| {}), changed: None };
        let shown = |actions: &[Option<Severity>]| -> Vec<Option<String>> {
            let actions: Vec<_> = actions.iter().copied().map(action).collect();
            let entries = entries(&actions).into_iter().map(|entry| match entry {
                ListEntry::Item(item) => item.icon.map(|icon| icon.to_string()),
                _ => Some("-".into()),
            });
            entries.collect()
        };
        let bulb = |name: &str| Some(format!("expui/codeInsight/{name}.svg"));
        let (quick, plain, line) = (bulb("quickfixBulb"), bulb("intentionBulb"), Some("-".to_owned()));
        assert_eq!(shown(&[Some(Severity::Error), Some(Severity::Warning), None]), [quick.clone(), quick, line.clone(), None]);
        assert_eq!(shown(&[Some(Severity::Warning), None]), [plain, line, None]);
    }
}
