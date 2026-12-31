// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/terminal/frontend/src/com/intellij/terminal/frontend/toolwindow/impl/TerminalTabCloseListenerImpl.kt
// - platform/lang-impl/src/com/intellij/execution/TerminateRemoteProcessDialog.java
// - plugins/terminal/frontend/src/com/intellij/terminal/frontend/action/RevealFileInReworkedTerminalAction.kt
// - platform/platform-impl/src/com/intellij/ide/actions/ToolWindowTabRenameActionBase.kt

//! The Terminal tool window in the frame.

use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::rename_popup::{RenamePopup, RenamePopupEvent};

use super::*;
use crate::terminal::{TerminalView, TerminalViewsEvent};

impl Workbench {
    pub(super) fn terminals_event(
        &mut self,
        _: &Entity<TerminalViews>,
        event: &TerminalViewsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TerminalViewsEvent::Focus | TerminalViewsEvent::Closed => {
                let takes_focus = matches!(event, TerminalViewsEvent::Focus) || self.is_active(layout::TERMINAL, window, cx);
                let is_shown = self.tool_windows.iter().any(|tool| tool.id == layout::TERMINAL && tool.visible);
                if is_shown
                    && takes_focus
                    && let Some(handle) = self.focus_handle_of(layout::TERMINAL, cx)
                {
                    handle.focus(window, cx);
                }
            }
            TerminalViewsEvent::Hide => self.hide_tool_window(layout::TERMINAL, window, cx),
            TerminalViewsEvent::Rename(index) => self.rename_terminal(*index, window, cx),
            TerminalViewsEvent::FocusEditor => self.activate_editor(window, cx),
            TerminalViewsEvent::AskToClose(view) => {
                self.terminals_to_close.push(view.clone());
                if self.terminals_to_close.len() == 1 {
                    self.ask_to_close_terminal(window, cx);
                }
            }
            TerminalViewsEvent::ContextMenu(view, position) => {
                let shown = view.read(cx);
                let entries = context_menus::terminal_menu(&|id| shown.is_enabled(id), cx);
                let view = view.clone();
                let choose = move |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| {
                    this.perform_in_terminal(&view, &id, window, cx);
                };
                jolt_ui::popup_menu::ContextMenu::show(self, |this| &mut this.context_menu, entries, *position, choose, window, cx);
            }
        }
        cx.notify();
    }

    /// After a layout was applied: starts a terminal if the tool window is shown without tabs.
    pub(super) fn start_shown_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tool_windows.iter().any(|tool| tool.id == layout::TERMINAL && tool.visible) {
            self.terminals.update(cx, |terminals, cx| terminals.shown(window, cx));
        }
    }

    fn perform_in_terminal(&mut self, view: &Entity<TerminalView>, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if id == "Terminal.PasteFromHistory" {
            view.focus_handle(cx).focus(window, cx);
            crate::content_chooser::paste_from_history(&self.root, window, cx);
        } else {
            view.update(cx, |view, cx| view.perform(id, window, cx));
        }
    }

    /// `RevealFileInReworkedTerminalAction`: a new tab in the folder of a file.
    pub(super) fn open_in_terminal(&mut self, path: &MachinePath, window: &mut Window, cx: &mut Context<Self>) {
        // First, or showing the empty tool window starts another one.
        self.terminals.update(cx, |terminals, cx| terminals.new_tab(Some(path.to_path_buf()), window, cx));
        self.show_tool_window(layout::TERMINAL, window, cx);
    }

    /// `ToolWindowTabRenameActionBase`: the popup points at the tab.
    pub(super) fn rename_terminal(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let contents = self.terminals.read(cx).contents();
        let (Some(tab), Some(anchor)) = (contents.tabs.get(index), contents.strip.tab_bounds(index)) else { return };
        let (view, title) = (tab.view.clone(), tab.title.clone());
        let label = ActionTexts::message("messages.TerminalBundle", "action.RenameSession.newSessionName.label", &[], cx);
        let popup = cx.new(|cx| RenamePopup::new(label.unwrap_or_default(), &title, anchor, window, cx));
        cx.subscribe_in(&popup, window, move |this, popup, event: &RenamePopupEvent, window, cx| match event {
            RenamePopupEvent::Applied(name) => {
                this.terminals.update(cx, |terminals, cx| terminals.rename(&view, name.clone(), cx));
            }
            RenamePopupEvent::Closed => {
                if this.rename_popup.take_if(|(_, shown)| shown == popup).is_some() {
                    if popup.read(cx).has_focus(window, cx) {
                        view.focus_handle(cx).focus(window, cx);
                    }
                    cx.notify();
                }
            }
        })
        .detach();
        self.rename_popup = Some((window.window_handle().window_id(), popup));
        cx.notify();
    }

    /// The popup, if it shows in this window: a tool window can have its own.
    pub(super) fn rename_popup_in(&self, window: &Window) -> Option<Entity<RenamePopup>> {
        let (shown_in, popup) = self.rename_popup.as_ref()?;
        (*shown_in == window.window_handle().window_id()).then(|| popup.clone())
    }

    /// `TerminateRemoteProcessDialog.show`.
    fn ask_to_close_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.terminals_to_close.first().cloned() else { return };
        let contents = self.terminals.read(cx).contents();
        let Some(name) = contents.position(&view).map(|index| contents.tabs[index].title.clone()) else {
            self.terminals_to_close.remove(0);
            return self.ask_to_close_terminal(window, cx);
        };
        let text = |key: &str, arguments: &[&str]| ActionTexts::message("messages.LangBundle", key, arguments, cx).unwrap_or_default();
        let options = AlertOptions {
            title: text("one.process.is.running.dialog.title", &[]),
            message: text("terminate.process.confirmation.text", &[&name]),
            options: vec![text("button.terminate", &[]), "Cancel".into()],
            default: 0,
            icon: AlertIcon::Warning,
            do_not_ask: None,
            help: None,
        };
        let (this, frame) = (cx.weak_entity(), window.window_handle());
        let done = move |chosen: Option<usize>, cx: &mut App| {
            this.update(cx, |this, cx| {
                this.terminals_to_close.retain(|other| *other != view);
                if chosen == Some(0) {
                    this.terminals.update(cx, |terminals, cx| terminals.close_view(&view, cx));
                }
                let this = cx.weak_entity();
                let next = move |_, window: &mut Window, cx: &mut App| this.update(cx, |this, cx| this.ask_to_close_terminal(window, cx));
                cx.defer(move |cx| drop(frame.update(cx, next)));
            })
            .ok();
        };
        AlertDialog::show(options, window, done, cx);
    }
}
