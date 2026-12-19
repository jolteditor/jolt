// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/actions/EditSourceInNewWindowAction.java
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/EditorTabbedContainer.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/DockableEditorTabbedContainer.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/FileEditorManagerImpl.kt

use super::*;
use gpui::{TitlebarOptions, WeakEntity, WindowBounds, WindowOptions};

/// A satellite is a view on the project's file state. Saving, conflict
/// resolution, and crash recovery stay with the original editor area.
pub(super) struct Satellite {
    owner: WeakEntity<EditorArea>,
    side: usize,
    source: usize,
}

impl Satellite {
    fn dock(&self, cx: &mut App) {
        let _ = self.owner.update(cx, |area, cx| {
            area.groups.floating.remove(&self.side);
            let Some(i) = area.tabs.iter().position(|t| t.in_side(self.side)) else { return };
            let dest = if area.groups.layout.contains(self.source) { self.source } else { area.groups.layout.first() };
            area.choose_side(i, self.side);
            let tab = &mut area.tabs[i];
            tab.mirrors.remove(&dest);
            tab.side = dest;
            area.select_group(i);
            area.normalize_groups();
            cx.notify();
        });
    }
    fn perform(&mut self, event: &jolt_ui::PerformAction, window: &mut Window, cx: &mut Context<Self>) {
        match event.id.as_ref() {
            "CloseContent" | "MoveEditorToOppositeTabGroup" => {
                self.dock(cx);
                window.remove_window();
            }
            "SaveAll" | "SaveDocument" => {
                let _ = self.owner.update(cx, |area, cx| area.save_all(false, window, cx));
            }
            _ => cx.propagate(),
        }
    }
}
impl Render for Satellite {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = self.owner.upgrade().and_then(|owner| {
            let area = owner.read(cx);
            let t = area.tabs.iter().find(|t| t.in_side(self.side))?;
            let content = if t.side == self.side { &t.content } else { t.mirrors.get(&self.side)? };
            Some(match content {
                TabContent::Editor(ed) => ed.clone().into_any_element(),
                TabContent::Notice(text) => area.render_notice(text.clone(), cx).into_any_element(),
            })
        });
        if content.is_none() {
            window.defer(cx, |window, _| window.remove_window())
        }
        div().size_full().bg(editor::background(cx.theme())).on_action(cx.listener(Self::perform)).children(content)
    }
}
impl EditorArea {
    pub(super) fn detach(&mut self, index: usize, position: Option<gpui::Point<Pixels>>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(index) else { return };
        let source = tab.side;
        if !self.groups.layout.contains(source) {
            return;
        }
        let path = tab.path.clone();
        // EditorTabbedContainerDragOutDelegate passes the editor window size.
        let preferred = self
            .groups
            .panes
            .get(&source)
            .map(|s| s.get())
            .filter(|s| s.width > px(0.) && s.height > px(0.))
            .unwrap_or(window.viewport_size());
        let pointer = position.unwrap_or_else(|| Bounds::new(gpui::Point::default(), window.viewport_size()).center());
        let (display_id, bounds) = jolt_ui::drag_image::detached_bounds(window, pointer, preferred, cx);
        let options = WindowOptions {
            display_id,
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some(tab.name.clone()), ..Default::default() }),
            ..Default::default()
        };
        self.groups.next += 1;
        let side = self.groups.next;
        let owner = cx.weak_entity();
        let task = cx.open_window(options, move |window, cx| {
            cx.new(|cx: &mut Context<Satellite>| {
                if let Some(area) = owner.upgrade() {
                    cx.observe(&area, |_, _, cx| cx.notify()).detach();
                    cx.observe_release_in(&area, window, |_, _, window, _| window.remove_window()).detach();
                    area.update(cx, |area, cx| {
                        let Some(i) = area.tabs.iter().position(|t| t.path == path && t.in_side(source)) else { return };
                        area.choose_side(i, source);
                        let tab = &mut area.tabs[i];
                        tab.preview = false;
                        tab.side = side;
                        if let TabContent::Editor(ed) = &tab.content {
                            window.focus(&ed.focus_handle(cx), cx)
                        }
                        area.groups.floating.insert(side, window.window_handle());
                        area.normalize_groups();
                        if area.active == Some(i) {
                            area.active = None;
                            let dest = if area.groups.layout.contains(source) { source } else { area.groups.layout.first() };
                            if let Some(j) = area.selected(dest) {
                                area.choose_side(j, dest);
                                area.select_group(j)
                            }
                        }
                        cx.notify();
                    });
                }
                let view = cx.weak_entity();
                window.on_window_should_close(cx, move |_, cx| {
                    let _ = view.update(cx, |view, cx| view.dock(cx));
                    true
                });
                Satellite { owner, side, source }
            })
        });
        cx.spawn(async move |_, _| {
            if let Err(e) = task.await {
                log::error!("Cannot open editor window: {e}");
            }
        })
        .detach();
    }
}
