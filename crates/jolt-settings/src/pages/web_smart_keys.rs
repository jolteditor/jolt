// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from xml/impl/src/com/intellij/application/options/editor/WebSmartKeysConfigurable.kt.

//! Editor | General | Smart Keys | HTML/CSS.

use gpui::{App, Context, IntoElement, ParentElement, Render, SharedString, Styled, Window, div, px};
use jolt_editor::{SmartKeysSettings, TagSettings};
use jolt_ui::checkbox::CheckBox;

use crate::form::{Cell, Row, layout};
use crate::text::message;

pub const ID: &str = "editor.preferences.webOptions";

const BUNDLE: &str = "messages.XmlBundle";

/// An option's place in the settings; none for what Jolt doesn't do yet, which is on by default.
type TagOption = (&'static str, Option<fn(&mut TagSettings) -> &mut bool>);

const TAGS: (&str, [TagOption; 7]) = (
    "xml.editor.options.misc.title",
    [
        ("smart.keys.insert.closing.tag.on.tag.completion", Some(|settings| &mut settings.end_tags)),
        ("smart.keys.insert.required.attributes.on.tag.completion", None),
        ("smart.keys.insert.required.subtags.on.tag.completion", None),
        ("smart.keys.start.attribute.on.tag.completion", None),
        ("smart.keys.add.quotes.for.attribute.value.on.typing.equal.and.attribute.completion", Some(|settings| &mut settings.quotes)),
        ("smart.keys.auto.close.tag.on.typing.less", Some(|settings| &mut settings.close_tags)),
        ("smart.keys.simultaneous.tags.editing", Some(|settings| &mut settings.same_names)),
    ],
);
const CSS: (&str, [TagOption; 1]) = (
    "xml.editor.options.css.title",
    [("smart.keys.select.whole.css.identifiers.on.double.click", Some(|settings| &mut settings.whole_css_names))],
);

fn groups() -> [(&'static str, &'static [TagOption]); 2] {
    [(TAGS.0, &TAGS.1), (CSS.0, &CSS.1)]
}

/// `WebSmartKeysConfigurable`.
pub struct WebSmartKeysPage {
    settings: TagSettings,
    /// The page's width, which the group titles' lines reach.
    width: f32,
    /// The width the rows need, from the last layout.
    preferred_width: f32,
}

impl WebSmartKeysPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self { settings: SmartKeysSettings::get(cx).tags, width: 0., preferred_width: 0. }
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width;
    }

    pub fn preferred_width(&self) -> f32 {
        self.preferred_width
    }

    pub fn is_modified(&self, cx: &App) -> bool {
        self.settings != SmartKeysSettings::get(cx).tags
    }

    pub fn apply(&mut self, cx: &mut Context<Self>) {
        let settings = SmartKeysSettings { tags: self.settings, ..SmartKeysSettings::get(cx) };
        cx.set_global(settings);
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.settings = SmartKeysSettings::get(cx).tags;
        cx.notify();
    }

    fn option(&self, &(key, option): &TagOption, window: &Window, cx: &mut Context<Self>) -> Row {
        let text = message(BUNDLE, key, cx);
        let width = CheckBox::width(&text, window, cx);
        let check = match option {
            None => CheckBox::new(key, text.clone(), true).unported(),
            Some(option) => {
                let page = cx.weak_entity();
                CheckBox::new(key, text.clone(), *option(&mut self.settings.clone())).on_toggle(move |checked, _, cx| {
                    page.update(cx, |page, cx| {
                        *option(&mut page.settings) = checked;
                        cx.notify();
                    })
                    .ok();
                })
            }
        };
        Row::new(vec![Cell::checkbox(check, width).searchable(text)]).indent(1)
    }
}

impl Render for WebSmartKeysPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows = Vec::new();
        for (title, options) in groups() {
            rows.push(Row::group(message(BUNDLE, title, cx)));
            rows.extend(options.iter().map(|option| self.option(option, window, cx)));
        }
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
    let keys = groups().into_iter().flat_map(|(title, options)| std::iter::once(title).chain(options.iter().map(|(key, _)| *key)));
    keys.map(|key| message(BUNDLE, key, cx)).collect()
}
