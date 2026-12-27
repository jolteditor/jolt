// Copyright 2000-2021 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lang-impl/src/com/intellij/application/options/editor/EditorSmartKeysConfigurable.kt.

//! Editor | General | Smart Keys. The options that IntelliJ's language plugins add aren't there.

use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled, Subscription, Window, div, px,
};
use jolt_editor::{SmartBackspace, SmartKeysSettings};
use jolt_ui::checkbox::CheckBox;
use jolt_ui::combo_box::{ComboBox, ComboBoxEvent};

use crate::form::{Cell, MEDIUM_ROW_GAP, Row, layout};
use crate::text::message;

pub const ID: &str = "editor.preferences.smartKeys";

const BUNDLE: &str = "messages.ApplicationBundle";
const DOUBLE_CTRL: &str = "checkbox.enable.double.ctrl";
/// `SmartBackspaceMode`, in its order.
const BACKSPACE: [(SmartBackspace, &str); 3] = [
    (SmartBackspace::Off, "combobox.smart.backspace.off"),
    (SmartBackspace::AutoIndent, "combobox.smart.backspace.smart"),
    (SmartBackspace::Indent, "combobox.smart.backspace.simple"),
];
const PASTE: [&str; 4] = [
    "combobox.paste.reformat.none",
    "combobox.paste.reformat.indent.block",
    "combobox.paste.reformat.indent.each.line",
    "combobox.paste.reformat.reformat.block",
];

/// An option's place in the settings, or none with its default for what Jolt doesn't do yet.
enum Of {
    Setting(fn(&mut SmartKeysSettings) -> &mut bool),
    Unported(bool),
}

const OPTIONS: [(&str, Of); 10] = [
    ("checkbox.smart.home", Of::Setting(|settings| &mut settings.smart_home)),
    ("checkbox.smart.end.on.blank.line", Of::Setting(|settings| &mut settings.smart_end)),
    ("checkbox.insert.pair.bracket", Of::Setting(|settings| &mut settings.pair_brackets)),
    ("checkbox.insert.pair.quote", Of::Setting(|settings| &mut settings.pair_quotes)),
    ("checkbox.reformat.on.typing.rbrace", Of::Unported(true)),
    ("checkbox.use.camelhumps.words", Of::Setting(|settings| &mut settings.camel_words)),
    ("checkbox.honor.camelhumps.words.settings.on.double.click", Of::Setting(|settings| &mut settings.camel_double_click)),
    ("checkbox.surround.selection.on.typing.quote.or.brace", Of::Setting(|settings| &mut settings.surround_selection)),
    (DOUBLE_CTRL, Of::Unported(true)),
    ("checkbox.tab.exists.brackets.and.quotes", Of::Setting(|settings| &mut settings.tab_exits)),
];
const ENTER_OPTIONS: [(&str, Of); 4] = [
    ("checkbox.smart.indent", Of::Setting(|settings| &mut settings.indent_on_enter)),
    ("checkbox.insert.pair.curly.brace", Of::Setting(|settings| &mut settings.brace_on_enter)),
    ("checkbox.close.block.comment", Of::Setting(|settings| &mut settings.close_comment_on_enter)),
    ("checkbox.javadoc.stub.after.slash.star.star", Of::Unported(true)),
];
const REFORMAT_AGAIN: (&str, Of) = ("reformat.again.to.remove.custom.line.breaks", Of::Unported(false));

fn text(key: &str, cx: &mut App) -> SharedString {
    let text = message(BUNDLE, key, cx);
    // `ModifierKeyDoubleClickHandler.getMultiCaretActionModifier`.
    let modifier = if cfg!(target_os = "macos") { "⌥" } else { "Ctrl" };
    if key == DOUBLE_CTRL { text.replace("{0}", modifier).into() } else { text }
}

/// `EditorSmartKeysConfigurable`.
pub struct SmartKeysPage {
    settings: SmartKeysSettings,
    backspace: Entity<ComboBox>,
    paste: Entity<ComboBox>,
    /// The page's width, which the group title's line reaches.
    width: f32,
    /// The width the rows need (the panel's preferred width), from the last layout.
    preferred_width: f32,
    _subscriptions: [Subscription; 1],
}

impl SmartKeysPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let settings = SmartKeysSettings::get(cx);
        let items = BACKSPACE.iter().map(|(_, key)| text(key, cx)).collect();
        let selected = BACKSPACE.iter().position(|(mode, _)| *mode == settings.backspace).unwrap_or_default();
        let backspace = cx.new(|cx| ComboBox::new(items, selected, cx));
        let items = PASTE.iter().map(|key| text(key, cx)).collect();
        // `INDENT_EACH_LINE`.
        let paste = cx.new(|cx| ComboBox::new(items, 2, cx));
        let subscription = cx.subscribe(&backspace, |page, _, ComboBoxEvent::Changed(index), cx| {
            page.settings.backspace = BACKSPACE[*index].0;
            cx.notify();
        });
        Self { settings, backspace, paste, width: 0., preferred_width: 0., _subscriptions: [subscription] }
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width;
    }

    pub fn preferred_width(&self) -> f32 {
        self.preferred_width
    }

    /// The settings with this page's options. Those of its subpages stay.
    fn changed(&self, cx: &App) -> SmartKeysSettings {
        let SmartKeysSettings { tags, json, markdown, yaml_keys_on_paste, .. } = SmartKeysSettings::get(cx);
        SmartKeysSettings { tags, json, markdown, yaml_keys_on_paste, ..self.settings }
    }

    pub fn is_modified(&self, cx: &App) -> bool {
        self.changed(cx) != SmartKeysSettings::get(cx)
    }

    pub fn apply(&mut self, cx: &mut Context<Self>) {
        let settings = self.changed(cx);
        cx.set_global(settings);
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        *self = Self::new(cx);
        cx.notify();
    }

    fn option(&self, (key, of): &(&'static str, Of), window: &Window, cx: &mut Context<Self>) -> Row {
        let text = text(key, cx);
        let width = CheckBox::width(&text, window, cx);
        let check = match *of {
            Of::Unported(checked) => CheckBox::new(*key, text.clone(), checked).unported(),
            Of::Setting(option) => {
                let page = cx.weak_entity();
                CheckBox::new(*key, text.clone(), *option(&mut self.settings.clone())).on_toggle(move |checked, _, cx| {
                    page.update(cx, |page, cx| {
                        *option(&mut page.settings) = checked;
                        cx.notify();
                    })
                    .ok();
                })
            }
        };
        Row::new(vec![Cell::checkbox(check, width).searchable(text)])
    }
}

impl Render for SmartKeysPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows: Vec<Row> = OPTIONS.iter().map(|option| self.option(option, window, cx)).collect();
        rows.push(Row::group(message(BUNDLE, "group.enter.title", cx)));
        rows.extend(ENTER_OPTIONS.iter().map(|option| self.option(option, window, cx).indent(1)));
        let combo = |combo: &Entity<ComboBox>, cx: &App| {
            Cell::combo(combo.clone(), combo.read(cx).preferred_width(window, cx)).searchable_items(super::appearance::items(combo, cx))
        };
        // A group's bottom gap (`BottomGap.MEDIUM`).
        rows.push(Row::labeled(message(BUNDLE, "combobox.smart.backspace", cx), vec![combo(&self.backspace, cx)]).top_gap(MEDIUM_ROW_GAP));
        rows.push(Row::labeled(message(BUNDLE, "combobox.paste.reformat", cx), vec![combo(&self.paste, cx).unported()]));
        rows.push(self.option(&REFORMAT_AGAIN, window, cx));
        let (form, width, height) = layout(rows, Some(self.width), window, cx);
        if width != self.preferred_width {
            self.preferred_width = width;
            cx.notify();
        }
        div().w(px(width.max(self.width))).h(px(height)).child(form)
    }
}

/// The page's texts, for the settings search.
pub(crate) fn search_hits(cx: &mut App) -> Vec<SharedString> {
    let options = OPTIONS.iter().chain(&ENTER_OPTIONS).chain([&REFORMAT_AGAIN]).map(|(key, _)| *key);
    let others = ["group.enter.title", "combobox.smart.backspace", "combobox.paste.reformat"];
    let keys: Vec<_> = options.chain(others).chain(BACKSPACE.map(|(_, key)| key)).chain(PASTE).collect();
    keys.into_iter().map(|key| text(key, cx)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn the_subpages_options_stay(cx: &mut gpui::TestAppContext) {
        let page = cx.new(SmartKeysPage::new);
        cx.update(|cx| {
            let mut settings = SmartKeysSettings::get(cx);
            (settings.json.comma_on_enter, settings.yaml_keys_on_paste, settings.tags.quotes) = (false, false, false);
            cx.set_global(settings);
            page.update(cx, |page, cx| {
                assert!(!page.is_modified(cx));
                page.apply(cx);
            });
            assert!(SmartKeysSettings::get(cx) == settings);
        });
    }
}
