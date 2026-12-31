// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/intention/impl/ShowIntentionActionsHandler.kt
// - platform/scratch/backend/src/com/intellij/ide/scratch/ScratchFromSelectionIntention.java

//! The list of what can be done at the caret (`ShowIntentionActionsAction`).

use std::rc::Rc;

use jolt_editor::{CommandPreview, ContextAction};

use super::*;
use crate::action_list;
use crate::intention_preview::{IntentionPreview, Previewed, PreviewedList};

const SCRATCH: &str = "Create new scratch file from selection";

impl EditorArea {
    /// `ShowIntentionActionsHandler.invoke`: the list of what the servers offer at the caret.
    pub(super) fn show_context_actions(
        &mut self,
        editor: Entity<Editor>,
        path: MachinePathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_from_menu = std::mem::take(&mut self.shows_actions_from_menu);
        let of = editor.clone();
        let list = move |this: &mut Self, mut actions: Vec<ContextAction>, window: &mut Window, cx: &mut Context<Self>| {
            let file = path.clone();
            if let Some(text) = editor.read(cx).selected_text() {
                let this = cx.weak_entity();
                // `ScratchFromSelectionIntention.invoke`.
                let run = move |window: &mut Window, cx: &mut App| {
                    let language = crate::scratches::language_of_selection(&path);
                    this.update(cx, |this, cx| this.create_scratch(language, text.clone(), path.parent(), window, cx, |_, _, _, _| {}))
                        .ok();
                };
                actions.push(ContextAction::new(SCRATCH, run));
            }
            if actions.is_empty() {
                return editor.update(cx, |editor, cx| {
                    editor.actions_closed(cx);
                    // `showEmptyMenuFeedback`.
                    if is_from_menu {
                        editor.information_hint("No context actions available at this location", cx);
                    }
                });
            }
            action_list::show_at_caret(this, |this| &mut this.context_menu, actions, (editor, file), window, cx);
        };
        action_list::find(&of, list, window, cx);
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
    pub fn show(
        &mut self,
        path: MachinePathBuf,
        selected: Option<(SharedString, Option<CommandPreview>, gpui::Bounds<Pixels>)>,
        cx: &mut App,
    ) {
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
