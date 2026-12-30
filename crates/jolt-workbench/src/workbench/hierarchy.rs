// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/ide/hierarchy/actions/BrowseHierarchyActionBase.java
// - platform/lsp-impl/src/impl/features/hierarchy/LspHierarchyUtil.kt

//! The Hierarchy tool window in the frame: opening it for the caret's function or type, and what it asks of the frame.

use super::*;
use crate::hierarchy_view::{Base, HierarchyEvent, HierarchyViews, HierarchyViewsEvent};

impl Workbench {
    /// `BrowseHierarchyActionBase.actionPerformed` at the caret; false without a server that knows.
    pub(super) fn browse_hierarchy(&mut self, types: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let editors = self.editors.read(cx);
        let Some(path) = editors.active_path().map(|path| self.root.join(path)) else { return false };
        let Some(editor) = editors.cached_editor(&path) else { return false };
        let client = self.language_servers.read(cx).clients_of(&path).find(|client| client.has_hierarchy(types)).cloned();
        let Some(client) = client else { return false };
        let editor = editor.read(cx);
        let (text, offset) = (editor.document().rope(), editor.caret_offset());
        // Until the server names it.
        let name = jolt_lsp::word_at(text, offset).unwrap_or_default();
        let base = Base { client, types, position: jolt_lsp::to_position(text, offset), path, name };
        self.hierarchy_views.update(cx, |views, cx| views.browse(base, None, window, cx));
        true
    }

    pub(super) fn hierarchy_views_event(
        &mut self,
        _: &Entity<HierarchyViews>,
        event: &HierarchyViewsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            HierarchyViewsEvent::Show => {
                self.set_on_stripe(layout::HIERARCHY, true);
                self.show_tool_window(layout::HIERARCHY, window, cx);
            }
            HierarchyViewsEvent::Hide => {
                self.hide_tool_window(layout::HIERARCHY, window, cx);
                self.set_on_stripe(layout::HIERARCHY, false);
            }
            HierarchyViewsEvent::View(_, HierarchyEvent::Open { target, focus }) => {
                self.editors.update(cx, |editors, cx| editors.navigate_to_place(target, *focus, window, cx));
            }
            HierarchyViewsEvent::View(view, HierarchyEvent::ContextMenu(position)) => {
                let shown = view.read(cx);
                let Some((path, kind, other)) = shown.selected(cx) else { return };
                let (view, position) = (view.clone(), *position);
                let info = FileInfo::read(&path, None, cx);
                let show = move |this: &mut Self, info: FileInfo, window: &mut Window, cx: &mut Context<Self>| {
                    let context = FileContext::new(&path, info, this.editors.read(cx).is_annotated(&path, cx));
                    let mut entries = context_menus::hierarchy_menu(&context, view.read(cx).relation(), &kind, other, cx);
                    this.present_fetch(&mut entries, cx);
                    let choose = move |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| {
                        if !view.update(cx, |view, cx| view.perform(&id, window, cx)) {
                            this.perform_on_file(&id, &context, window, cx);
                        }
                    };
                    jolt_ui::popup_menu::ContextMenu::show(this, |this| &mut this.context_menu, entries, position, choose, window, cx);
                };
                jolt_ui::popup_menu::ContextMenu::fill(self, |this| &mut this.context_menu, info, position, show, window, cx);
            }
            HierarchyViewsEvent::View(..) => {}
        }
        cx.notify();
    }

    /// `ToolWindow.setAvailable`: a tool window without tabs isn't on the stripe.
    pub(super) fn set_on_stripe(&mut self, id: &str, on: bool) {
        if let Some(tool) = self.tool_windows.iter_mut().find(|tool| tool.id == id) {
            tool.on_stripe = on;
        }
    }
}
