// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/intention/impl/ShowIntentionActionsHandler.kt
// - platform/lang-impl/src/com/intellij/codeInsight/intention/impl/IntentionListStep.java
// - platform/lang-impl/src/com/intellij/codeInsight/intention/impl/CachedIntentions.java

//! The list of what can be done at the caret (`ShowIntentionActionsAction`).

use std::rc::Rc;
use std::sync::Arc;

use jolt_editor::{ContextAction, Severity};
use jolt_ui::list_popup::{ListEntry, ListItem, ListStyle};

use super::*;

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
            actions.push(ContextAction { text: SCRATCH.into(), fixes: None, run: Rc::new(run) });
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
        let style = ListStyle { speed_search: true, choosing_action: Some("ShowIntentionActions"), above, ..ListStyle::default() };
        let entries = entries(&actions);
        let choose = move |_: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| {
            if let Some(action) = id.parse::<usize>().ok().and_then(|index| actions.get(index)) {
                let run = action.run.clone();
                // It may change this view.
                window.defer(cx, move |window, cx| run(window, cx));
            }
        };
        ContextMenu::show_list_styled(self, |this| &mut this.context_menu, entries, position, style, choose, window, cx);
        let editor = editor.downgrade();
        self.context_menu.on_close(move |cx| _ = editor.update(cx, |editor, cx| editor.actions_closed(cx)));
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
        let action = |fixes| ContextAction { text: "Do".into(), fixes, run: Rc::new(|_, _| {}) };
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
