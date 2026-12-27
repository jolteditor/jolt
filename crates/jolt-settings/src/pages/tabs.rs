// Copyright 2000-2023 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/application/options/editor/EditorTabsConfigurable.kt
// - platform/editor-ui-api/src/com/intellij/ide/ui/UISettingsState.kt

use crate::{
    PreviewTabs,
    form::{Cell, Row, layout},
    text::message,
};
use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled, Subscription, Window, div, px,
};
use jolt_ui::{
    checkbox::CheckBox,
    combo_box::{ComboBox, ComboBoxEvent},
    form::field_width,
    int_text_field::{self, IntTextField},
    text_field::{TextField, TextFieldEvent},
};

const BUNDLE: &str = "messages.ApplicationBundle";
/// `ide.max.editor.tabs`.
const LIMITS: std::ops::RangeInclusive<i32> = 1..=100;
const KEYS: [&str; 7] = [
    "combobox.editor.tab.placement",
    "checkbox.show.file.icon.in.editor.tabs",
    "checkbox.show.file.extension.in.editor.tabs",
    "checkbox.show.directory.for.non.unique.files",
    "tabs.close.button.placement",
    "checkbox.smart.tab.preview",
    "editbox.tab.limit",
];
const POSITIONS: [&str; 5] = ["top", "left", "bottom", "right", "none"];
const BUTTONS: [&str; 3] = ["right", "left", "none"];

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct TabOptions {
    pub placement: usize,
    pub close: usize,
    pub icons: bool,
    pub extensions: bool,
    /// `UISettings.showDirectoryForNonUniqueFilenames`.
    pub directories: bool,
    pub limit: usize,
}
impl Default for TabOptions {
    fn default() -> Self {
        Self { placement: 0, close: 0, icons: true, extensions: true, directories: true, limit: 30 }
    }
}
impl gpui::Global for TabOptions {}
impl TabOptions {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or_default()
    }
    pub fn vertical(self) -> bool {
        matches!(self.placement, 1 | 3)
    }
    pub fn hidden(self) -> bool {
        self.placement == 4
    }
    /// `EditorWindow.updateTabsVisibility`: whether the editors show without their tabs.
    pub fn hides_tabs(cx: &gpui::App) -> bool {
        Self::get(cx).hidden() || jolt_ui::ide_scale::is_presentation_mode(cx)
    }
    pub fn after(self) -> bool {
        matches!(self.placement, 2 | 3)
    }
    pub fn load(v: &serde_json::Value) -> Self {
        let mut opts = Self::default();
        opts.placement = POSITIONS.iter().position(|s| v["placement"] == *s).unwrap_or_default();
        opts.close = BUTTONS.iter().position(|s| v["close"] == *s).unwrap_or_default();
        opts.icons = v["icons"] != false;
        opts.extensions = v["extensions"] != false;
        opts.directories = v["directories"] != false;
        opts.limit = v["limit"].as_u64().unwrap_or(opts.limit as u64).clamp(1, 100) as usize;
        opts
    }
    pub fn json(self) -> serde_json::Value {
        serde_json::json!({"placement":POSITIONS[self.placement],"close":BUTTONS[self.close],"icons":self.icons,"extensions":self.extensions,"directories":self.directories,"limit":self.limit})
    }
}

pub struct TabsPage {
    placement: Entity<ComboBox>,
    close: Entity<ComboBox>,
    limit: Entity<TextField>,
    icons: bool,
    extensions: bool,
    directories: bool,
    preview: bool,
    width: f32,
    preferred: f32,
    _subscriptions: Vec<Subscription>,
}
pub fn search_hits(cx: &mut App) -> Vec<SharedString> {
    KEYS.iter().map(|k| message(BUNDLE, k, cx)).collect()
}
fn combo(items: &[&str], selected: usize, cx: &mut Context<TabsPage>) -> Entity<ComboBox> {
    let choices = items.iter().map(|name| message(BUNDLE, &format!("combobox.tab.placement.{name}"), cx)).collect();
    cx.new(|cx| ComboBox::new(choices, selected, cx))
}
impl TabsPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let opts = TabOptions::get(cx);
        let placement = combo(&POSITIONS, opts.placement, cx);
        let close = combo(&BUTTONS, opts.close, cx);
        let limit = cx.new(|cx| {
            let mut field = TextField::new(cx);
            field.set_text(&opts.limit.to_string(), cx);
            field
        });
        let subscriptions = vec![
            cx.subscribe(&placement, |_, _, _: &ComboBoxEvent, cx| cx.notify()),
            cx.subscribe(&close, |_, _, _: &ComboBoxEvent, cx| cx.notify()),
            cx.subscribe(&limit, |_, _, _: &TextFieldEvent, cx| cx.notify()),
        ];
        Self {
            placement,
            close,
            limit,
            icons: opts.icons,
            extensions: opts.extensions,
            directories: opts.directories,
            preview: cx.try_global::<PreviewTabs>().is_some_and(|v| v.0),
            width: 0.,
            preferred: 0.,
            _subscriptions: subscriptions,
        }
    }
    fn options(&self, cx: &App) -> TabOptions {
        let limit = int_text_field::value(&self.limit, Some(&LIMITS), cx).map_or(TabOptions::get(cx).limit, |limit| limit as _);
        TabOptions {
            placement: self.placement.read(cx).selected(),
            close: self.close.read(cx).selected(),
            icons: self.icons,
            extensions: self.extensions,
            directories: self.directories,
            limit,
        }
    }
    pub fn set_width(&mut self, width: f32) {
        self.width = width
    }
    pub fn preferred_width(&self) -> f32 {
        self.preferred
    }
    pub fn is_modified(&self, cx: &App) -> bool {
        let options = TabOptions::get(cx);
        self.options(cx) != options
            || int_text_field::is_changed(&self.limit, options.limit, cx)
            || self.preview != cx.try_global::<PreviewTabs>().is_some_and(|v| v.0)
    }
    pub fn apply(&mut self, cx: &mut Context<Self>) {
        let options = self.options(cx);
        cx.set_global(options);
        cx.set_global(PreviewTabs(self.preview));
        cx.refresh_windows()
    }
    pub fn reset(&mut self, cx: &mut Context<Self>) {
        *self = Self::new(cx);
        cx.notify()
    }
}
impl Render for TabsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let labels = search_hits(cx);
        let visible = !self.options(cx).hidden();
        let page = cx.weak_entity();
        let check = |key: usize, value: bool, set: fn(&mut Self, bool), cx: &App| {
            let title = labels[key].clone();
            let width = CheckBox::width(&title, window, cx);
            let page = page.clone();
            let control = CheckBox::new(KEYS[key], title.clone(), value).enabled(visible || key == 5).on_toggle(move |v, _, cx| {
                let _ = page.update(cx, |page, cx| {
                    set(page, v);
                    cx.notify()
                });
            });
            Row::new(vec![Cell::checkbox(control, width).searchable(title)]).indent(1)
        };
        let choice = |key: usize, combo: &Entity<ComboBox>, cx: &App| {
            Row::labeled(
                format!("{}:", labels[key]),
                vec![Cell::combo(combo.clone(), combo.read(cx).preferred_width(window, cx)).searchable(labels[key].clone())],
            )
            .indent(1)
        };
        let width = field_width(4, window, cx);
        let rows = vec![
            Row::group(message(BUNDLE, "group.tab.appearance", cx)),
            choice(0, &self.placement, cx),
            check(1, self.icons, |p, v| p.icons = v, cx),
            check(2, self.extensions, |p, v| p.extensions = v, cx),
            check(3, self.directories, |p, v| p.directories = v, cx),
            choice(4, &self.close, cx),
            Row::group(message(BUNDLE, "group.tab.opening.policy", cx)),
            check(5, self.preview, |p, v| p.preview = v, cx),
            Row::group(message(BUNDLE, "group.tab.closing.policy", cx)),
            Row::labeled(
                labels[6].clone(),
                vec![Cell::field(IntTextField::new(self.limit.clone(), width).range(LIMITS), width).searchable(labels[6].clone())],
            )
            .indent(1),
        ];
        let (form, width, height) = layout(rows, Some(self.width), window, cx);
        if width != self.preferred {
            self.preferred = width;
            cx.notify()
        }
        div().w(px(width.max(self.width))).h(px(height)).child(form)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip_and_bound_tab_preferences() {
        let opts = TabOptions::load(&serde_json::json!({"placement":"left","close":"none","limit":999}));
        assert!(opts.vertical());
        assert_eq!(opts.limit, 100);
        assert_eq!(opts.close, 2);
        assert!(TabOptions::load(&opts.json()) == opts);
        assert!(TabOptions::load(&serde_json::Value::Null) == TabOptions::default());
    }
}
