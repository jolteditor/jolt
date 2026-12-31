// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/ui/CommitMessage.java
// - platform/vcs-impl/src/com/intellij/vcs/commit/message/ReformatCommitMessageAction.java

//! The field for a commit's message, with what is wrong with the message and what can be done about it.

mod inspections;

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Subscription, Task, WeakEntity, Window, div,
};
use jolt_editor::{ActionRequest, ContextAction, Diagnostic, Document, Editor, EditorEvent};
use jolt_settings::commit_message_inspections::{CommitMessageSettings, InspectionProfile};
use jolt_ui::PerformAction;
use jolt_ui::popup_menu::{ActionKeystrokes, ActionShortcuts, ContextMenu};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::action_list;
use inspections::{Fix, Problem, message, problems};

const REFORMAT: &str = "Vcs.ReformatCommitMessage";
/// `DaemonCodeAnalyzerSettings.getAutoReparseDelay`.
const INSPECTION_DELAY: Duration = Duration::from_millis(300);

/// `CommitMessage`: the message's editor and what belongs to it.
pub(crate) struct CommitMessage {
    editor: Entity<Editor>,
    root: MachinePathBuf,
    profile: InspectionProfile,
    inspection: Option<Task<()>>,
    menu: ContextMenu,
    _subscriptions: Vec<Subscription>,
}

/// `createCommitMessageEditor`: plain text in the editors' font, its lines wrapped at the field's width. The message is
/// checked by the rules of the project at `root`.
pub(crate) fn field(
    root: &MachinePath,
    text: &str,
    placeholder: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<CommitMessage> {
    let editor = cx.new(|cx| {
        let mut editor = Editor::new(Arc::new(Document::from_text(text)), window, cx);
        editor.set_embedded(placeholder, cx);
        // `SoftWrapsEditorCustomization.ENABLED`.
        editor.set_soft_wraps(true, cx);
        // `ErrorStripeEditorCustomization.ENABLED`.
        editor.show_field_bars(cx);
        // A one-pixel caret (`EditorTextField.setupTextFieldEditor`).
        editor.set_line_cursor_width(1., cx);
        editor
    });
    cx.new(|cx| CommitMessage::new(root, editor, cx))
}

impl CommitMessage {
    fn new(root: &MachinePath, editor: Entity<Editor>, cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        let actions = {
            let this = this.clone();
            move |request: ActionRequest, cx: &mut App| {
                let this = this.clone();
                // The editor asks while it is being updated.
                Some(cx.spawn(async move |cx| this.read_with(cx, |message, cx| message.actions(&request, &this, cx)).unwrap_or_default()))
            }
        };
        editor.update(cx, |editor, _| editor.set_action_provider(Some(Rc::new(actions))));
        let changed = cx.subscribe(&editor, |this, _, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::DocumentChanged(_)) {
                this.inspect_soon(cx);
            }
        });
        // `CommitMessageInspectionProfile.TOPIC`.
        let settings = cx.observe_global::<CommitMessageSettings>(|this, cx| this.read_settings(cx));
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if ActionKeystrokes::matches(REFORMAT, &event.keystroke, cx)
                && this.update(cx, |this, cx| this.reformat_by_key(window, cx)).unwrap_or(false)
            {
                cx.stop_propagation();
            }
        });
        let _subscriptions = vec![changed, settings, keys];
        let mut message = Self {
            editor,
            root: root.to_owned(),
            profile: InspectionProfile::default(),
            inspection: None,
            menu: ContextMenu::default(),
            _subscriptions,
        };
        message.read_settings(cx);
        message
    }

    pub fn editor(&self) -> &Entity<Editor> {
        &self.editor
    }

    fn read_settings(&mut self, cx: &mut Context<Self>) {
        self.profile = InspectionProfile::read(&self.root);
        let margin = self.profile.field_margin(&self.root);
        self.editor.update(cx, |editor, cx| editor.set_field_margin(margin, cx));
        self.inspect_soon(cx);
    }

    fn inspect_soon(&mut self, cx: &mut Context<Self>) {
        self.inspection = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(INSPECTION_DELAY).await;
            this.update(cx, |this, cx| {
                let found = this.problems(cx).into_iter().map(|problem| Diagnostic {
                    range: problem.range,
                    severity: problem.severity,
                    tag: None,
                    tooltip: problem.message.clone(),
                    message: problem.message,
                });
                let found = found.collect();
                this.editor.update(cx, |editor, cx| editor.set_diagnostics(found, cx));
            })
            .ok();
        }));
    }

    fn problems(&self, cx: &App) -> Vec<Problem> {
        problems(self.editor.read(cx).document(), &self.profile, cx)
    }

    /// The fixes of the problems asked for. At the caret, a problem without one brings the light bulb.
    fn actions(&self, request: &ActionRequest, this: &WeakEntity<Self>, cx: &App) -> Vec<ContextAction> {
        let is_asked = |problem: &Problem| match request {
            ActionRequest::Problem(range, message) => (&problem.range, &problem.message) == (range, message),
            ActionRequest::Fixes(offset) | ActionRequest::All(offset, _) => (problem.range.start..=problem.range.end).contains(offset),
        };
        let mut fixes: Vec<(Fix, jolt_editor::Severity)> = Vec::new();
        let mut actions = Vec::new();
        for problem in self.problems(cx).into_iter().filter(is_asked) {
            if problem.fixes.is_empty() && matches!(request, ActionRequest::All(..)) {
                let nothing = ContextAction::new(problem.message.clone(), |_, _| {});
                actions.push(ContextAction { fixes: Some(problem.severity), is_empty: true, ..nothing });
            }
            // One of a kind (`IntentionActionWithTextCaching.equals`).
            for fix in problem.fixes {
                if !fixes.iter().any(|(known, _)| known.text_key() == fix.text_key()) {
                    fixes.push((fix, problem.severity));
                }
            }
        }
        // Reformat commit message is a `LowPriorityAction`, the others go by their texts.
        fixes.sort_by_key(|(fix, _)| (*fix == Fix::Reformat, message(fix.text_key(), &[], cx)));
        actions.extend(fixes.into_iter().map(|(fix, severity)| {
            let this = this.clone();
            let run = move |_: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| this.apply(&fix, cx)).ok();
            };
            let shortcut = if fix == Fix::Reformat { ActionShortcuts::text(REFORMAT, cx) } else { None };
            ContextAction { fixes: Some(severity), shortcut, ..ContextAction::new(message(fix.text_key(), &[], cx), run) }
        }));
        actions
    }

    fn apply(&mut self, fix: &Fix, cx: &mut Context<Self>) {
        let name = message(fix.text_key(), &[], cx);
        let profile = self.profile;
        self.editor.update(cx, |editor, cx| editor.in_named_command(Some(name), |editor| inspections::apply(fix, &profile, editor, cx)));
    }

    /// `ReformatCommitMessageAction`, for the message being written.
    fn reformat_by_key(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        let applies = self.editor.focus_handle(cx).is_focused(window)
            && self.problems(cx).iter().any(|problem| problem.fixes.contains(&Fix::Reformat));
        if applies {
            self.apply(&Fix::Reformat, cx);
        }
        applies
    }

    /// `ShowIntentionActionsHandler.invoke`, which says nothing when there is nothing to do.
    fn show_actions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (editor, file) = (self.editor.clone(), self.root.join("Dummy.txt"));
        let of = editor.clone();
        let list = move |this: &mut Self, mut actions: Vec<ContextAction>, window: &mut Window, cx: &mut Context<Self>| {
            // `EmptyIntentionActionFilter`.
            actions.retain(|action| !action.is_empty);
            if actions.is_empty() {
                return editor.update(cx, |editor, cx| editor.actions_closed(cx));
            }
            action_list::show_at_caret(this, |this| &mut this.menu, actions, (editor, file), window, cx);
        };
        action_list::find(&of, list, window, cx);
    }
}

impl Render for CommitMessage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .on_action(cx.listener(|this, action: &PerformAction, window, cx| match action.id.as_ref() {
                "ShowIntentionActions" => this.show_actions(window, cx),
                _ => cx.propagate(),
            }))
            .child(self.editor.clone())
            .children(self.menu.render(window))
    }
}

/// `getComment`.
pub(crate) fn message_text(message: &Entity<Editor>, cx: &App) -> String {
    message.read(cx).text().trim_end().to_owned()
}

/// `setText`: one step to undo, unless it is the text already. Whether it wasn't.
pub(crate) fn set_message(message: &Entity<Editor>, text: &str, cx: &mut App) -> bool {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    message.update(cx, |editor, cx| {
        let changes = editor.text() != text;
        if changes {
            editor.replace_text(0, editor.document().len_chars(), &text, cx);
        }
        changes
    })
}
