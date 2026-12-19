// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/toolWindow/ToolWindowDragHelper.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/FloatingDecorator.java
// - platform/platform-impl/src/com/intellij/ide/actions/ToolWindowMoveAction.java

use super::*;
use gpui::{Bounds, TitlebarOptions, WindowBounds, WindowOptions};

pub(super) struct ToolDrag(pub &'static str);
/// A floating tool window (`FloatingDecorator`): its header, with the title, the gear menu and
/// Hide, over its content, as the docked decorator has them.
pub(super) struct Detached {
    content: gpui::AnyView,
    tool: &'static str,
    title: SharedString,
    owner: gpui::WeakEntity<Workbench>,
    /// The main window, where the gear menu's choices run.
    main: gpui::AnyWindowHandle,
    menu: jolt_ui::popup_menu::ContextMenu,
}
impl Detached {
    fn show_options(&mut self, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let tool = self.tool;
        let Some(entries) = self.owner.upgrade().and_then(|owner| owner.read(cx).tool_options_entries(tool, cx)) else { return };
        jolt_ui::popup_menu::ContextMenu::show(
            self,
            |this| &mut this.menu,
            entries,
            position,
            move |this, id, _, cx| {
                let owner = this.owner.clone();
                let _ = this
                    .main
                    .update(cx, |_, window, cx| owner.update(cx, |workbench, cx| workbench.tool_option_chosen(tool, &id, window, cx)));
            },
            window,
            cx,
        );
    }
}
impl Render for Detached {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let tool = self.tool;
        let header = div()
            .flex_none()
            .h(tool_window::header_height(theme))
            .flex()
            .items_center()
            .pl(tool_window::header_toolbar_insets(theme).right)
            .pr(tool_window::header_toolbar_insets(theme).right)
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(self.title.clone()))
            .child(
                ActionButton::new(SharedString::from(format!("{tool}-floating-options")), general::MORE_VERTICAL)
                    .tooltip("Options")
                    .on_click(cx.listener(|this, event: &ClickEvent, window, cx| this.show_options(event.position(), window, cx))),
            )
            .child(
                // `HideAction` on a floating tool window: it docks again, hidden.
                ActionButton::new(SharedString::from(format!("{tool}-floating-hide")), general::HIDE).tooltip("Hide").on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let owner = this.owner.clone();
                        let _ = this.main.update(cx, |_, window, cx| {
                            owner.update(cx, |workbench, cx| {
                                workbench.redock(tool, window, cx);
                                workbench.hide_tool_window(tool, window, cx);
                            })
                        });
                    }),
                ),
            );
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(window_theme::background(theme))
            .font(jolt_ui::fonts::ui_font(&theme.ui_font_family))
            .text_size(theme.ui_font_size)
            .text_color(window_theme::foreground(theme))
            .child(header)
            .child(div().flex_1().min_h_0().child(self.content.clone()))
            .children(self.menu.render(window))
    }
}
impl Workbench {
    pub(super) fn dock_at(&mut self, id: &'static str, anchor: Anchor, split: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.redock(id, window, cx);
        self.hide_tool_window(id, window, cx);
        if let Some(tool) = self.tool_windows.iter_mut().find(|t| t.id == id) {
            tool.anchor = anchor;
            tool.split = split;
            tool.on_stripe = true;
        }
        self.show_tool_window(id, window, cx);
    }
    pub(super) fn redock(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(float) = self.floating.remove(id) {
            let _ = float.update(cx, |_, w, _| w.remove_window());
            self.show_tool_window(id, window, cx);
        }
    }
    pub(super) fn float_tool(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if self.floating.contains_key(id) {
            return;
        }
        let Some(tool) = self.tool_windows.iter().find(|t| t.id == id) else { return };
        let content: gpui::AnyView = match id {
            layout::PROJECT => self.project_view.clone().into(),
            "Commit" => self.commit_view.clone().into(),
            "Version Control" => self.log_view.clone().into(),
            _ => return,
        };
        let mut size = window.viewport_size();
        match tool.anchor {
            Anchor::Left => size.width = self.left_width,
            Anchor::Right => size.width = self.right_width,
            Anchor::Bottom => size.height = self.bottom_height,
        }
        let bounds = Bounds::centered_at(window.bounds().center(), size);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some(tool.title.clone()), ..Default::default() }),
            ..Default::default()
        };
        let title = tool.title.clone();
        self.hide_tool_window(id, window, cx);
        let owner = cx.weak_entity();
        let weak_owner = owner.clone();
        let handle = window.window_handle();
        let task = cx.open_window(options, move |window, cx| {
            window.on_window_should_close(cx, move |_, cx| {
                let _ = handle.update(cx, |_, parent, cx| {
                    owner.update(cx, |this, cx| {
                        this.floating.remove(id);
                        this.show_tool_window(id, parent, cx);
                    })
                });
                true
            });
            let title = title.clone();
            cx.new(|_| Detached { content, tool: id, title, owner: weak_owner, main: handle, menu: Default::default() })
        });
        cx.spawn_in(window, async move |this, cx| {
            let opened = task.await;
            let _ = this.update_in(cx, |this, window, cx| match opened {
                Ok(handle) => {
                    this.floating.insert(id, handle);
                    cx.notify();
                }
                Err(e) => {
                    this.show_tool_window(id, window, cx);
                    notify_error(window, "tool.window", "Cannot float tool window", &e.to_string(), cx);
                }
            });
        })
        .detach();
    }
}
