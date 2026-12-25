// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/problemsView/ui/src/com/intellij/analysis/problemsView/toolWindow/ProblemsView.java
// - platform/problemsView/ui/src/com/intellij/analysis/problemsView/toolWindow/ShowProblemsViewQuickFixesAction.kt

//! The Problems tool window in the frame: its tabs in the header, and what it asks of the frame.

use jolt_ui::list_popup::{ListEntry, ListItem, PopupWindow};
use jolt_ui::popup_menu::ContextMenu;

use super::*;
use crate::problems_view::{ProblemsView, ProblemsViewEvent, Tab};
use crate::tab_navigation::TabStep;

impl Workbench {
    pub(super) fn problems_view_event(
        &mut self,
        view: &Entity<ProblemsView>,
        event: &ProblemsViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ProblemsViewEvent::Open(path, Some(offset)) => {
                self.editors.update(cx, |editors, cx| editors.navigate_to(path.clone(), *offset, true, window, cx))
            }
            ProblemsViewEvent::Open(path, None) => self.editors.update(cx, |editors, cx| editors.open(path.clone(), window, cx)),
            ProblemsViewEvent::Show(path, offset, preview) => {
                // `isActiveTab`.
                if self.is_active(layout::PROBLEMS, window, cx) {
                    self.editors.update(cx, |editors, cx| editors.show_place(path.clone(), *offset, *preview, window, cx));
                }
            }
            ProblemsViewEvent::ContextMenu(position) => {
                let (entries, view) = (view.read(cx).menu_entries(cx), view.clone());
                let choose = move |_: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| {
                    view.update(cx, |view, cx| view.perform(&id, window, cx));
                };
                ContextMenu::show(self, |this| &mut this.context_menu, entries, *position, choose, window, cx);
            }
            ProblemsViewEvent::Options(position) => {
                let (shown, view, main) = (view.downgrade(), view.downgrade(), window.window_handle());
                let choose = move |id: SharedString, cx: &mut App| {
                    let view = view.clone();
                    main.update(cx, |_, window, cx| view.update(cx, |view, cx| view.perform(&id, window, cx)).ok()).ok();
                };
                let position = window.bounds().origin + *position;
                let entries = move |cx: &mut App| shown.read_with(cx, |view, cx| view.option_entries(cx)).ok();
                self.toolbar_popup = PopupWindow::open_group(entries, position, window, choose, cx);
            }
            ProblemsViewEvent::Fixes { editor, offset, fixes, position } => {
                // `positionCaret`.
                editor.update(cx, |editor, cx| editor.move_caret_and_center(*offset, cx));
                let error = fixes.iter().any(|fix| fix.fixes == Some(jolt_editor::Severity::Error));
                let icon = if error { "expui/codeInsight/quickfixBulb.svg" } else { "expui/codeInsight/intentionBulb.svg" };
                let item = |(index, fix): (usize, &jolt_editor::ContextAction)| {
                    ListEntry::Item(ListItem::new(index.to_string(), fix.text.clone()).icon(icon))
                };
                let entries = fixes.iter().enumerate().map(item).collect();
                let (fixes, editor, main) = (fixes.clone(), editor.clone(), window.window_handle());
                let choose = move |id: SharedString, cx: &mut App| {
                    let Some(fix) = id.parse::<usize>().ok().and_then(|index| fixes.get(index)) else { return };
                    let (run, editor) = (fix.run.clone(), editor.clone());
                    main.update(cx, |_, window, cx| {
                        editor.focus_handle(cx).focus(window, cx);
                        window.defer(cx, move |window, cx| run(window, cx));
                    })
                    .ok();
                };
                let position = window.bounds().origin + *position;
                self.toolbar_popup = Some(PopupWindow::open(None, entries, Default::default(), position, window, choose, cx));
            }
        }
        cx.notify();
    }

    /// `ProblemsView.toggleCurrentFileProblems`: hides the tool window if it shows the file's
    /// problems, else shows them there.
    pub(super) fn toggle_problems(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let visible = self.tool_windows.iter().any(|tool| tool.id == layout::PROBLEMS && tool.visible);
        let view = self.problems_view.read(cx);
        if visible && view.selected() == Tab::CurrentFile && view.current_file() == Some(path) {
            self.hide_tool_window(layout::PROBLEMS, window, cx);
        } else {
            self.problems_view.update(cx, |view, cx| view.select_tab(Tab::CurrentFile, cx));
            self.show_tool_window(layout::PROBLEMS, window, cx);
        }
    }

    pub(super) fn select_problem(&mut self, path: &Path, problem: &jolt_editor::Diagnostic, cx: &mut Context<Self>) {
        let visible = self.tool_windows.iter().any(|tool| tool.id == layout::PROBLEMS && tool.visible);
        if visible && self.problems_view.read(cx).selected() == Tab::CurrentFile {
            self.problems_view.update(cx, |view, cx| view.select_problem(path, problem, cx));
        }
    }

    fn select_problems_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        self.problems_view.update(cx, |view, cx| view.select_tab(tab, cx));
        self.problems_view.focus_handle(cx).focus(window, cx);
    }

    /// The header's tabs.
    pub(super) fn problems_tabs(&self, active: bool, cx: &Context<Self>) -> gpui::Div {
        let view = self.problems_view.read(cx);
        let selected = view.selected();
        let tab = |(index, tab): (usize, Tab)| {
            div()
                .flex_none()
                .h_full()
                .flex()
                .items_center()
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.tool_options(layout::PROBLEMS, ToolMenu::Tab(index), event.position, window, cx)
                    }),
                )
                .child(
                    ContentTab::new(("problems-tab", index), tab.title(cx))
                        .counter(view.count(tab))
                        .selected(tab == selected)
                        .active(active)
                        .multiple(true)
                        .on_click(cx.listener(move |this, _, window, cx| this.select_problems_tab(tab, window, cx))),
                )
                .into_any_element()
        };
        let tabs = Tab::ALL.into_iter().enumerate().map(tab).collect();
        self.problems_tab_strip.render(tabs, Tab::ALL.iter().position(|tab| *tab == selected), cx)
    }

    pub(super) fn step_problems_tab(&mut self, step: TabStep, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.problems_view.read(cx).selected();
        let selected = Tab::ALL.iter().position(|tab| *tab == selected).unwrap_or_default();
        if let Some(target) = step.target(selected, Tab::ALL.len()) {
            self.select_problems_tab(Tab::ALL[target], window, cx);
        }
    }

    /// `TabContentLayout.showMorePopup`.
    pub(super) fn show_hidden_problems_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hidden = self.problems_tab_strip.hidden();
        let tabs = hidden.into_iter().filter_map(|index| Some((index, *Tab::ALL.get(index)?)));
        let entries = tabs.map(|(index, tab)| ListEntry::Item(ListItem::new(index.to_string(), tab.title(cx)))).collect();
        let origin = window.bounds().origin + self.problems_tab_strip.popup_origin();
        let (this, main) = (cx.weak_entity(), window.window_handle());
        let choose = move |id: SharedString, cx: &mut App| {
            let Some(tab) = id.parse::<usize>().ok().and_then(|index| Tab::ALL.get(index).copied()) else { return };
            main.update(cx, |_, window, cx| this.update(cx, |this, cx| this.select_problems_tab(tab, window, cx)).ok()).ok();
        };
        self.toolbar_popup = Some(PopupWindow::open(None, entries, Default::default(), origin, window, choose, cx));
    }
}
