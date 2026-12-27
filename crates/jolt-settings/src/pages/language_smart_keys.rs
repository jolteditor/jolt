// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - xml/impl/src/com/intellij/application/options/editor/WebSmartKeysConfigurable.kt
// - json/src/com/intellij/json/editor/JsonSmartKeysConfigurable.kt
// - plugins/yaml/src/smart/YAMLSmartOptionsProvider.kt

//! The pages below Editor | General | Smart Keys: check boxes for one language each.

use gpui::{App, Context, IntoElement, ParentElement, Render, SharedString, Styled, Window, div, px};
use jolt_editor::SmartKeysSettings;
use jolt_ui::checkbox::CheckBox;

use crate::form::{Cell, Row, layout};
use crate::text::message;

/// An option's text and its place in the settings; none for what Jolt doesn't do yet, which is on by default.
type KeyOption = (&'static str, Option<fn(&mut SmartKeysSettings) -> &mut bool>);

/// A page's texts and options.
pub struct Language {
    pub id: &'static str,
    bundle: &'static str,
    /// With a title or not.
    groups: &'static [(Option<&'static str>, &'static [KeyOption])],
}

/// `WebSmartKeysConfigurable`.
pub const WEB: Language = Language {
    id: "editor.preferences.webOptions",
    bundle: "messages.XmlBundle",
    groups: &[
        (
            Some("xml.editor.options.misc.title"),
            &[
                ("smart.keys.insert.closing.tag.on.tag.completion", Some(|keys| &mut keys.tags.end_tags)),
                ("smart.keys.insert.required.attributes.on.tag.completion", None),
                ("smart.keys.insert.required.subtags.on.tag.completion", None),
                ("smart.keys.start.attribute.on.tag.completion", None),
                ("smart.keys.add.quotes.for.attribute.value.on.typing.equal.and.attribute.completion", Some(|keys| &mut keys.tags.quotes)),
                ("smart.keys.auto.close.tag.on.typing.less", Some(|keys| &mut keys.tags.close_tags)),
                ("smart.keys.simultaneous.tags.editing", Some(|keys| &mut keys.tags.same_names)),
            ],
        ),
        (
            Some("xml.editor.options.css.title"),
            &[("smart.keys.select.whole.css.identifiers.on.double.click", Some(|keys| &mut keys.tags.whole_css_names))],
        ),
    ],
};

/// `YAMLSmartOptionsProvider`.
pub const YAML: Language = Language {
    id: "editor.preferences.yamlOptions",
    bundle: "messages.YAMLBundle",
    groups: &[(None, &[("yaml.smartkeys.option.paste", Some(|keys| &mut keys.yaml_keys_on_paste))])],
};

/// `JsonSmartKeysConfigurable`.
pub const JSON: Language = Language {
    id: "editor.preferences.jsonOptions",
    bundle: "messages.JsonBundle",
    groups: &[(
        None,
        &[
            ("settings.smart.keys.insert.missing.comma.on.enter", Some(|keys| &mut keys.json.comma_on_enter)),
            ("settings.smart.keys.insert.missing.comma.after.matching.braces.and.quotes", Some(|keys| &mut keys.json.comma_after_pair)),
            ("settings.smart.keys.automatically.manage.commas.when.pasting.json.fragments", Some(|keys| &mut keys.json.commas_on_paste)),
            ("settings.smart.keys.escape.text.on.paste.in.string.literals", Some(|keys| &mut keys.json.escape_pasted)),
            ("settings.smart.keys.automatically.add.quotes.to.property.names.when.typing.comma", Some(|keys| &mut keys.json.quote_names)),
            (
                "settings.smart.keys.automatically.add.whitespace.when.typing.comma.after.property.names",
                Some(|keys| &mut keys.json.space_after_colon),
            ),
            (
                "settings.smart.keys.automatically.move.comma.after.the.property.name.if.typed.inside.quotes",
                Some(|keys| &mut keys.json.colon_out),
            ),
            (
                "settings.smart.keys.automatically.move.comma.after.the.property.value.or.array.element.if.inside.quotes",
                Some(|keys| &mut keys.json.comma_out),
            ),
        ],
    )],
};

impl Language {
    fn places(&self) -> impl Iterator<Item = fn(&mut SmartKeysSettings) -> &mut bool> + use<> {
        self.groups.iter().flat_map(|(_, options)| options.iter().filter_map(|(_, place)| *place))
    }

    /// The page's texts, for the settings search.
    pub(crate) fn search_hits(&self, cx: &mut App) -> Vec<SharedString> {
        let keys = self.groups.iter().flat_map(|(title, options)| title.iter().copied().chain(options.iter().map(|(key, _)| *key)));
        keys.map(|key| message(self.bundle, key, cx)).collect()
    }
}

pub struct LanguageSmartKeysPage {
    language: &'static Language,
    settings: SmartKeysSettings,
    /// The page's width, which the group titles' lines reach.
    width: f32,
    /// The width the rows need, from the last layout.
    preferred_width: f32,
}

impl LanguageSmartKeysPage {
    pub fn new(language: &'static Language, cx: &mut Context<Self>) -> Self {
        Self { language, settings: SmartKeysSettings::get(cx), width: 0., preferred_width: 0. }
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width;
    }

    pub fn preferred_width(&self) -> f32 {
        self.preferred_width
    }

    /// The settings with this page's options as they are on it.
    fn applied(&self, cx: &App) -> SmartKeysSettings {
        let (mut settings, mut own) = (SmartKeysSettings::get(cx), self.settings);
        for place in self.language.places() {
            *place(&mut settings) = *place(&mut own);
        }
        settings
    }

    pub fn is_modified(&self, cx: &App) -> bool {
        self.applied(cx) != SmartKeysSettings::get(cx)
    }

    pub fn apply(&mut self, cx: &mut Context<Self>) {
        let settings = self.applied(cx);
        cx.set_global(settings);
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.settings = SmartKeysSettings::get(cx);
        cx.notify();
    }

    fn option(&self, &(key, place): &KeyOption, indent: usize, window: &Window, cx: &mut Context<Self>) -> Row {
        let text = message(self.language.bundle, key, cx);
        let width = CheckBox::width(&text, window, cx);
        let check = match place {
            None => CheckBox::new(key, text.clone(), true).unported(),
            Some(place) => {
                let page = cx.weak_entity();
                CheckBox::new(key, text.clone(), *place(&mut self.settings.clone())).on_toggle(move |checked, _, cx| {
                    page.update(cx, |page, cx| {
                        *place(&mut page.settings) = checked;
                        cx.notify();
                    })
                    .ok();
                })
            }
        };
        Row::new(vec![Cell::checkbox(check, width).searchable(text)]).indent(indent)
    }
}

impl Render for LanguageSmartKeysPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows = Vec::new();
        for (title, options) in self.language.groups {
            if let Some(title) = title {
                rows.push(Row::group(message(self.language.bundle, title, cx)));
            }
            rows.extend(options.iter().map(|option| self.option(option, usize::from(title.is_some()), window, cx)));
        }
        let (form, width, height) = layout(rows, Some(self.width), window, cx);
        if width != self.preferred_width {
            self.preferred_width = width;
            cx.notify();
        }
        div().w(px(width.max(self.width))).h(px(height)).child(form)
    }
}
