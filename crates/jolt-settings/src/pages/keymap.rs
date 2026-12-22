// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/ui/KeymapPanel.java
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/ui/KeymapPanelUi.java

use crate::form::{COMPONENT_GAP, DEFAULT_GAP, SMALL_ROW_GAP};
use crate::keymap::{Keymaps, Overrides};
use gpui::{App, AppContext as _, Context, Entity, Render, SharedString, Window, div, prelude::*, px, uniform_list};
use jolt_actions::{ActionSystem, MAC_KEYMAP, strip_mnemonic};
use jolt_ui::{
    ActiveTheme,
    button::Button,
    search_field::SearchFieldWithExtension,
    text_field::{TextField, TextFieldEvent},
    tree::TreeLayout,
};
use std::rc::Rc;

pub struct KeymapPage {
    bundled: Rc<ActionSystem>,
    names: Vec<(String, String)>,
    selected: Option<String>,
    edits: Overrides,
    filter: Entity<TextField>,
    status: SharedString,
}
impl KeymapPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let bundled = cx.try_global::<Keymaps>().map(|keymaps| keymaps.bundled.clone());
        let system = bundled.unwrap_or_else(|| ActionSystem::load_bundled(MAC_KEYMAP).into());
        let mut ids: Vec<_> = system.keymap.action_ids().chain(jolt_editor::ACTIONS.iter().copied()).collect();
        ids.extend([
            "RecentLocations",
            "ShowBookmarks",
            "SplitVertically",
            "SplitHorizontally",
            "PinActiveEditorTab",
            "SaveAll",
            "ReopenClosedTab",
            "ToggleBookmark",
        ]);
        ids.sort_unstable();
        ids.dedup();
        let mut names: Vec<_> = ids
            .into_iter()
            .map(|id| {
                let label = system
                    .registry
                    .get(id)
                    .and_then(|def| def.text.as_deref())
                    .map(strip_mnemonic)
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| id.to_owned());
                (label, id.to_owned())
            })
            .collect();
        names.sort_by_cached_key(|entry| entry.0.to_lowercase());
        let filter = cx.new(TextField::new);
        cx.subscribe(&filter, |this, _, _: &TextFieldEvent, cx| {
            this.selected = None;
            this.status = "".into();
            cx.notify();
        })
        .detach();
        Self {
            bundled: system,
            names,
            selected: None,
            edits: cx.try_global::<Overrides>().cloned().unwrap_or_default(),
            filter,
            status: "".into(),
        }
    }
    pub fn is_modified(&self, cx: &App) -> bool {
        self.edits != cx.try_global::<Overrides>().cloned().unwrap_or_default()
    }
    pub fn apply(&mut self, cx: &mut Context<Self>) {
        cx.set_global(self.edits.clone());
        cx.notify();
    }
    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.edits = cx.try_global::<Overrides>().cloned().unwrap_or_default();
        self.status = "".into();
        cx.notify();
    }
    /// The Add Keyboard Shortcut dialog, for the selected action.
    fn add_shortcut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else { return };
        let this = cx.weak_entity();
        let apply = move |edits: Overrides, cx: &mut App| {
            this.update(cx, |this, cx| {
                this.edits = edits;
                cx.notify();
            })
            .ok();
        };
        crate::keymap::add_keyboard_shortcut(&id, self.edits.clone(), self.bundled.clone(), window, apply, cx);
    }
}
impl Render for KeymapPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let border = theme.color_or("Component.borderColor", 0x393B40);
        let selected = theme.color_or("Tree.selectionBackground", 0x2E436E);
        let row_height = TreeLayout::from_theme(cx).row_height;
        let map = self.edits.applied_to(&self.bundled).keymap;
        let query = self.filter.read(cx).text().to_lowercase();
        let rows: Vec<_> = self
            .names
            .iter()
            .filter(|(label, id)| label.to_lowercase().contains(&query) || id.to_lowercase().contains(&query))
            .cloned()
            .collect();
        let available = self.selected.is_some();
        let edited = self.selected.as_ref().is_some_and(|id| self.edits.0.contains_key(id));
        let list = uniform_list(
            "keymap-actions",
            rows.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|i| {
                        let (name, id) = rows[i].clone();
                        let label = map
                            .shortcuts(&id)
                            .iter()
                            .map(|s| {
                                let strokes: Vec<_> = std::iter::once(&s.first)
                                    .chain(s.second.as_ref())
                                    .map(|k| (k.ctrl, k.alt, k.shift, k.meta, k.key.as_str()))
                                    .collect();
                                jolt_ui::popup_menu::mac_shortcut_text(&strokes)
                            })
                            .collect::<Vec<_>>()
                            .join(", ");
                        div()
                            .id(("binding", i))
                            .w_full()
                            .gap(px(DEFAULT_GAP))
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(DEFAULT_GAP))
                            .h(px(row_height))
                            .whitespace_nowrap()
                            .when(this.selected.as_ref() == Some(&id), |d| d.bg(selected))
                            .child(div().flex_1().min_w_0().overflow_hidden().child(name))
                            .child(label)
                            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                                this.selected = Some(id.clone());
                                this.status = id.clone().into();
                                if ev.click_count() == 2 {
                                    this.add_shortcut(window, cx);
                                }
                                cx.notify();
                            }))
                    })
                    .collect()
            }),
        )
        .size_full();
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(SMALL_ROW_GAP))
            .p(px(DEFAULT_GAP))
            .text_color(theme.color_or("Label.foreground", 0xDFE1E5))
            .child(
                div().flex().items_center().gap(px(DEFAULT_GAP)).child(MAC_KEYMAP).child(
                    div()
                        .flex_1()
                        .h(px(jolt_ui::form::FIELD_HEIGHT))
                        .child(SearchFieldWithExtension::new("Search actions").editor(self.filter.clone())),
                ),
            )
            .child(div().flex_1().min_h_0().border_1().border_color(border).child(list))
            .child(div().child(self.status.clone()))
            .child(
                div()
                    .flex()
                    .gap(px(COMPONENT_GAP))
                    .child(
                        Button::new("change-key", "Add Keyboard Shortcut")
                            .enabled(available)
                            .on_click(cx.listener(|this, _, window, cx| this.add_shortcut(window, cx))),
                    )
                    .child(Button::new("clear-key", "Remove Shortcut").enabled(available).on_click(cx.listener(|this, _, _, cx| {
                        if let Some(id) = &this.selected {
                            this.edits.set(id, Vec::new(), &this.bundled);
                            cx.notify();
                        }
                    })))
                    .child(Button::new("reset-key", "Reset Shortcut").enabled(edited).on_click(cx.listener(|this, _, _, cx| {
                        if let Some(id) = &this.selected {
                            this.edits.0.remove(id);
                            cx.notify();
                        }
                    }))),
            )
    }
}
