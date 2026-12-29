// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/vcs/console/VcsConsoleView.kt (createConsoleActions)
// - platform/consoleView/impl/src/com/intellij/execution/impl/ConsoleViewImpl.kt
// - platform/consoleView/impl/src/com/intellij/execution/actions/ClearConsoleAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/ScrollToTheEndToolbarAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/AbstractToggleUseSoftWrapsAction.java
// - platform/platform-api/src/com/intellij/openapi/ui/SimpleToolWindowPanel.java
// - platform/lang-impl/src/com/intellij/execution/console/FoldLinesLikeThis.java

//! A tool window's console: what programs print, with a toolbar at its left.

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, ParentElement as _, Pixels, Point, Render,
    SharedString, Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px,
};
use jolt_editor::{Editor, EditorEvent, console::ConsoleFolding};
use jolt_settings::{AppFlags, ConsoleOption};
use jolt_ui::action_toolbar::ActionToolbar;
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::popup_menu::{ActionGroups, ContextMenu, MenuIcon, MenuItem, present};
use jolt_ui::{ActionButton, ActiveTheme as _, PerformAction};

use crate::clipboard_diff::{CompareWithClipboard, SideText};
use crate::context_menus::{paste_action, show_nothing_to_copy};
use crate::main_menu::message;

const SOFT_WRAPS: &str = "EditorToggleUseSoftWraps";
const CLEAR: &str = "ConsoleView.ClearAll";
const FOLD_LIKE_THIS: &str = "ConsoleView.FoldLinesLikeThis";
/// `AllIcons.Actions.GC`.
const CLEAR_ICON: &str = "expui/general/delete.svg";
/// `SimpleToolWindowPanel.GAP`.
const TOOLBAR_GAP: Pixels = px(1.);

pub enum ConsoleEvent {
    /// All that it held is gone.
    Cleared,
    /// A scratch file with this text is wanted.
    NewScratch(String),
}

pub struct ConsoleView {
    editor: Entity<Editor>,
    context_menu: ContextMenu,
    _events: [Subscription; 2],
}

impl EventEmitter<ConsoleEvent> for ConsoleView {}
impl EventEmitter<CompareWithClipboard> for ConsoleView {}

impl Focusable for ConsoleView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.focus_handle(cx)
    }
}

impl ConsoleView {
    pub fn new(folding: ConsoleFolding, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| {
            let mut editor = Editor::console(folding, window, cx);
            editor.set_soft_wraps(ConsoleOption::SoftWraps.is_on(cx), cx);
            editor
        });
        let events = [
            cx.subscribe_in(&editor, window, |this, _, event: &EditorEvent, window, cx| match event {
                EditorEvent::ContentPopup { position } => this.show_menu(*position, window, cx),
                EditorEvent::DocumentChanged(_) => cx.notify(),
                _ => {}
            }),
            cx.observe_global_in::<AppFlags<ConsoleOption>>(window, |this, window, cx| {
                let wraps = ConsoleOption::SoftWraps.is_on(cx);
                this.editor.update(cx, |editor, cx| {
                    if editor.soft_wraps() != wraps {
                        editor.toggle_soft_wraps(wraps, window, cx);
                    }
                });
                cx.notify();
            }),
        ];
        Self { editor, context_menu: ContextMenu::default(), _events: events }
    }

    pub fn editor(&self) -> &Entity<Editor> {
        &self.editor
    }

    fn is_empty(&self, cx: &App) -> bool {
        self.editor.read(cx).document().len_chars() == 0
    }

    /// `ConsoleView.clear`.
    fn clear(&mut self, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| editor.clear_console(cx));
        cx.emit(ConsoleEvent::Cleared);
    }

    fn show_menu(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let editor = self.editor.read(cx);
        let (selects, is_empty, can_fold) = (editor.has_selection(), self.is_empty(cx), has_line_to_fold(editor));
        let entries = present(ActionGroups::entries_at("ConsoleView.PopupMenu", "EditorPopup", cx), &|item: &mut MenuItem| {
            present_item(item, selects, is_empty, can_fold, cx)
        });
        let chosen = |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| match id.as_ref() {
            CLEAR => this.clear(cx),
            "CompareClipboardWithSelection" => {
                let text = SideText::of_viewer(this.editor.read(cx), cx);
                cx.emit(CompareWithClipboard(text));
            }
            "NewScratchFile" => {
                if let Some(text) = this.editor.read(cx).selected_text() {
                    cx.emit(ConsoleEvent::NewScratch(text));
                }
            }
            "$SearchWeb" => {
                if let Some(text) = this.editor.read(cx).selected_text() {
                    crate::editor_actions::search_web(text, cx);
                }
            }
            // There is no file whose path could be copied.
            "CopyReferencePopupGroup" => {
                let position = this.editor.read(cx).popup_position(cx);
                show_nothing_to_copy(this, |this| &mut this.context_menu, position, window, cx);
            }
            _ => window.dispatch_action(Box::new(PerformAction { id }), cx),
        };
        ContextMenu::show(self, |this| &mut this.context_menu, entries, position, chosen, window, cx);
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> ActionToolbar {
        let end = message("messages.ActionsBundle", "action.EditorConsoleScrollToTheEnd.text", &[], cx);
        let pressed = cx.theme().color_or("ActionButton.pressedBackground", 0x4E5157);
        ActionToolbar::new("console-toolbar")
            .vertical()
            .button(
                ActionButton::new("console-soft-wraps", "expui/general/softWrap.svg")
                    .action(SOFT_WRAPS, None)
                    .selected(ConsoleOption::SoftWraps.is_on(cx), pressed, None)
                    .on_click(|_, _, cx| ConsoleOption::SoftWraps.toggle(cx)),
            )
            .button(
                ActionButton::new("console-end", "expui/general/scrollDown.svg")
                    .help(HelpTooltip::new(end))
                    .on_click(cx.listener(|this, _, _, cx| this.editor.update(cx, |editor, cx| editor.scroll_to_the_end(cx)))),
            )
            .button(
                ActionButton::new("console-clear", CLEAR_ICON)
                    .help(HelpTooltip::new(clear_text(cx)))
                    .disabled(self.is_empty(cx))
                    .on_click(cx.listener(|this, _, _, cx| this.clear(cx))),
            )
    }
}

fn clear_text(cx: &App) -> String {
    message("messages.ExecutionBundle", "clear.all.from.console.action.name", &[], cx)
}

/// `FoldLinesLikeThis.getSingleLineSelection`: there is text in the caret's line, or in what is selected of one line.
fn has_line_to_fold(editor: &Editor) -> bool {
    let document = editor.document();
    let (start, end) = editor.selected_range();
    let (first, last) = (document.position_of(start).0, document.position_of(end).0);
    let text = if start < end { document.text(start, end) } else { document.line_slice(first, 0, document.line_len(first)).to_string() };
    first == last && !text.trim().is_empty()
}

/// How an action shows in a console's menu, or that it doesn't.
fn present_item(item: &mut MenuItem, selects: bool, is_empty: bool, can_fold: bool, cx: &App) -> bool {
    match item.id.as_ref() {
        // Nothing can be changed.
        "$Cut" => {
            item.set_enabled(false);
            true
        }
        "PasteGroup" => {
            if let Some(paste) = paste_action(item) {
                (item.shortcut, item.icon) = (paste.shortcut, paste.icon);
            }
            item.submenu = None;
            item.set_enabled(false);
            true
        }
        "$Copy" | "$SearchWeb" => {
            item.set_enabled(selects);
            selects
        }
        "NewScratchFile" => {
            item.icon = MenuIcon::Path(jolt_ui::scratch_icon(jolt_ui::icons::file_types::TEXT).into());
            item.set_enabled(selects);
            selects
        }
        "CopyReferencePopupGroup" => {
            item.submenu = None;
            item.set_enabled(true);
            true
        }
        "CompareClipboardWithSelection" => {
            item.set_enabled(true);
            true
        }
        // Needs the settings for what folds in consoles.
        FOLD_LIKE_THIS => can_fold,
        CLEAR => {
            item.text = clear_text(cx).into();
            item.icon = MenuIcon::Path(CLEAR_ICON.into());
            item.set_enabled(!is_empty);
            true
        }
        _ => false,
    }
}

impl Render for ConsoleView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_scrolled = self.editor.read(cx).viewport().1 > 0.;
        let line = cx.theme().color_or("Borders.color", 0x26282C);
        div()
            .size_full()
            .flex()
            .child(self.toolbar(cx))
            .child(div().flex_none().w(TOOLBAR_GAP).h_full().when(is_scrolled, |gap| gap.bg(line)))
            .child(div().flex_1().min_w_0().h_full().flex().flex_col().child(self.editor.clone()))
            .children(self.context_menu.render(window))
    }
}
