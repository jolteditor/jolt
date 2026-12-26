// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/toolWindow/ToolWindowDragHelper.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/FloatingDecorator.java
// - platform/platform-impl/src/com/intellij/ide/actions/ToolWindowMoveAction.java

use super::*;
use gpui::{Bounds, TitlebarOptions, WindowBounds, WindowOptions, point};

pub(super) struct ToolDrag(pub &'static str);
/// A floating tool window (`FloatingDecorator`): the decorator it has when docked, header and
/// content, in a window of its own.
pub(super) struct Detached {
    tool: &'static str,
    owner: gpui::WeakEntity<Workbench>,
    /// How high its title bar row was when the window buttons went to their places.
    title_bar_height: Pixels,
}

/// The title bar row the header makes on macOS (`toolWindowTitleBarContent`): from the window's top to the header's bottom.
pub(super) fn title_bar_height(theme: &Theme) -> Pixels {
    floating_insets(theme).top + tool_window::header_height(theme)
}

impl Detached {
    fn new(tool: &'static str, owner: gpui::WeakEntity<Workbench>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // It shows the workbench's state, so it redraws as that changes.
        if let Some(workbench) = owner.upgrade() {
            cx.observe(&workbench, |_, _, cx| cx.notify()).detach();
        }
        // `FloatingDecorator`'s component listener and `movedOrResized`: the tool window keeps the
        // bounds its window moves or resizes to.
        cx.observe_window_bounds(window, |this: &mut Self, window, cx| {
            let (tool, bounds) = (this.tool, area_to_screen(window.bounds()));
            let _ = this.owner.update(cx, |workbench, _| {
                if let Some(tw) = workbench.tool_windows.iter_mut().find(|tw| tw.id == tool) {
                    tw.floating_bounds = Some(bounds);
                }
            });
        })
        .detach();
        Self { tool, owner, title_bar_height: title_bar_height(cx.theme()) }
    }
}
/// `IslandsUICustomization.decorateAndReturnHolder`: the holder keeps its insets (`Island.ToolWindow.insets`) in every
/// mode, and paints the island border only for a docked tool window (`type.isInternal`).
fn floating_insets(theme: &Theme) -> gpui::Edges<Pixels> {
    if theme.is_islands() { islands::tool_window_insets(theme) } else { gpui::Edges::default() }
}

impl Render for Detached {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tool = self.tool;
        // The workbench's menus open from this window as well.
        let (decorator, menu, title) = self
            .owner
            .update(cx, |workbench, cx| {
                let tw = workbench.tool_windows.iter().find(|tw| tw.id == tool).cloned();
                let title = tw.as_ref().map(|tw| tw.title.clone()).unwrap_or_default();
                (tw.map(|tw| workbench.render_tool_window(&tw, window, cx)), workbench.context_menu.render(window), title)
            })
            .unwrap_or_default();
        let blocker = jolt_ui::dialog::input_blocker(window, cx);
        // Where the window manager has no title bars: on Windows and macOS this window has the system's.
        let draws_title = cfg!(not(any(target_os = "windows", target_os = "macos")));
        let title = draws_title.then(|| jolt_ui::window_header::titled(title, false, window, cx)).flatten();
        let border = title.is_some().then(|| jolt_ui::window_header::border(window, cx)).flatten();
        let resize = title.is_some().then(|| jolt_ui::window_header::resize_handler(Default::default(), window, cx)).flatten();
        let theme = cx.theme();
        let insets = floating_insets(theme);
        // The compact mode has another header.
        let height = title_bar_height(theme);
        if std::mem::replace(&mut self.title_bar_height, height) != height {
            crate::place_window_buttons(window, height);
        }
        let content = div().flex_1().min_h_0().pt(insets.top).pr(insets.right).pb(insets.bottom).pl(insets.left).children(decorator);
        div()
            .size_full()
            .bg(tool_window::background(theme))
            .font(jolt_ui::fonts::ui_font(&theme.ui_font_family))
            .text_size(theme.ui_font_size)
            .text_color(window_theme::foreground(theme))
            // As in the frame (`Workbench::key_left_over`), whose editors take the focus.
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if !jolt_ui::popup_menu::ActionKeystrokes::matches("FocusEditor", &event.keystroke, cx) {
                    return;
                }
                cx.stop_propagation();
                let Some(owner) = this.owner.upgrade() else { return };
                cx.defer(move |cx| {
                    cx.with_window(owner.entity_id(), |window, cx| {
                        window.activate_window();
                        owner.update(cx, |workbench, cx| {
                            workbench.editors.update(cx, |editors, cx| editors.focus_active(window, cx));
                        });
                    });
                });
            }))
            .flex()
            .flex_col()
            .when_some(border, |frame, border| frame.border_1().border_color(border))
            .children(title)
            .child(content)
            .children(menu)
            .children(blocker)
            .children(resize)
    }
}
impl Workbench {
    /// `DockToolWindowAction` and the Dock Pinned view mode: the tool window goes back to its place
    /// in the frame, shown if it was.
    pub(super) fn redock(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tool) = self.tool_windows.iter_mut().find(|t| t.id == id) else { return };
        if !tool.floating {
            return;
        }
        tool.floating = false;
        let shown = std::mem::replace(&mut tool.visible, false);
        self.close_floating(id, cx);
        // With the size of its own, not its area's.
        if shown && self.make_visible(id, window, cx) {
            self.activate(id, window, cx);
        }
        cx.notify();
    }

    /// The Float view mode (`setToolWindowType(FLOATING)`): a shown tool window moves to a window
    /// of its own; a hidden one floats when it shows next.
    pub(super) fn float_tool(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tool) = self.tool_windows.iter_mut().find(|t| t.id == id) else { return };
        if tool.floating {
            return;
        }
        let shown = tool.visible;
        // Its docked area is left to the one it shared it with.
        self.remove_docked(id, window);
        let Some(tool) = self.tool_windows.iter_mut().find(|t| t.id == id) else { return };
        tool.floating = true;
        tool.visible = shown;
        if shown {
            // The frame's focus can't stay in a tool window that left it: it goes back to the
            // editor, and the tool window is active in its own window.
            if self.is_active(id, window, cx) {
                self.activate_editor(window, cx);
            }
            self.open_floating(id, window, cx);
        }
        cx.notify();
    }

    /// Closes the floating window of `id`, if it shows.
    pub(super) fn close_floating(&mut self, id: &'static str, cx: &mut App) {
        if let Some(float) = self.floating.remove(id) {
            let _ = float.update(cx, |_, w, _| w.remove_window());
        }
    }

    /// `ToolWindowManagerDecorators.addFloatingDecorator`: opens the floating window of `id`.
    pub(super) fn open_floating(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(float) = self.floating.get(id) {
            let _ = float.update(cx, |_, w, _| w.activate_window());
            return;
        }
        let Some(tool) = self.tool_windows.iter().find(|t| t.id == id) else { return };
        // `setExternalDecoratorBounds`: the bounds it last had, else its docked size centered on the frame.
        let bounds = tool.floating_bounds.map(area_from_screen).unwrap_or_else(|| {
            let docked = self.docked_sizes.borrow().get(id).copied();
            // `InternalDecoratorImpl.getSize`, with the island's holder in it.
            let insets = floating_insets(cx.theme());
            let docked = docked.map(|inner| inner + gpui::size(insets.left + insets.right, insets.top + insets.bottom));
            let size = docked.unwrap_or_else(|| {
                let mut size = window.viewport_size();
                match tool.anchor {
                    Anchor::Bottom => size.height *= tool.weight,
                    _ => size.width *= tool.weight,
                }
                size
            });
            // `setLocationRelativeTo`, in whole units.
            let bounds = Bounds::centered_at(window.bounds().center(), size);
            Bounds::new(point(bounds.origin.x.floor(), bounds.origin.y.floor()), bounds.size)
        });
        // `visibleWindowBounds = bounds`: the tool window keeps them from the start.
        if let Some(tool) = self.tool_windows.iter_mut().find(|t| t.id == id) {
            tool.floating_bounds = Some(area_to_screen(bounds));
        }
        let Some(tool) = self.tool_windows.iter().find(|t| t.id == id) else { return };
        let merged = cfg!(target_os = "macos");
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(tool.title.clone()),
                // On macOS the header is the title bar row (`mergeToolWindowHeaderIntoMacTitleBar`).
                appears_transparent: merged,
                traffic_light_position: merged.then(|| crate::traffic_light_position(title_bar_height(cx.theme()))),
            }),
            app_owns_titlebar_drag: merged,
            // A dialog the frame owns (`FloatingDecorator` is a `JDialog`): a normal window, which the
            // frame's activation orders above it.
            kind: gpui::WindowKind::Normal,
            ..Default::default()
        };
        let owner = cx.weak_entity();
        let main = window.window_handle();
        let task = cx.open_window(options, move |window, cx| {
            jolt_ui::owned_window::decorate_window_header(window, cx);
            let closing = owner.clone();
            jolt_ui::window_header::on_close(window, cx, move |window, cx| {
                // `FloatingDecorator.windowClosing`: it keeps its bounds and hides, still floating.
                let (bounds, owner) = (area_to_screen(window.bounds()), closing.clone());
                cx.defer(move |cx| {
                    let _ = main.update(cx, |_, window, cx| {
                        owner.update(cx, |this, cx| {
                            this.floating.remove(id);
                            if let Some(tw) = this.tool_windows.iter_mut().find(|tw| tw.id == id) {
                                tw.floating_bounds = Some(bounds);
                            }
                            this.hide_tool_window(id, window, cx);
                        })
                    });
                });
                true
            });
            cx.new(|cx| Detached::new(id, owner, window, cx))
        });
        cx.spawn_in(window, async move |this, cx| {
            let opened = task.await;
            let _ = this.update_in(cx, |this, window, cx| match opened {
                Ok(handle) => {
                    this.floating.insert(id, handle);
                    // `addFloatingDecorator` shows it, and showing activates it.
                    if let Some(focus) = this.focus_handle_of(id, cx) {
                        let _ = handle.update(cx, |_, window, cx| focus.focus(window, cx));
                    }
                    cx.notify();
                }
                Err(e) => {
                    if let Some(tw) = this.tool_windows.iter_mut().find(|tw| tw.id == id) {
                        tw.floating = false;
                        tw.visible = false;
                    }
                    this.show_tool_window(id, window, cx);
                    notify_error(window, "tool.window", "Cannot float tool window", &e.to_string(), cx);
                }
            });
        })
        .detach();
    }
}
