// Copyright 2000-2023 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/application/options/editor/CodeFoldingConfigurable.kt
// - platform/lang-impl/src/com/intellij/application/options/editor/BaseCodeFoldingOptionsProvider.kt
// - plugins/markdown/core/frontend/src/com/intellij/markdown/frontend/settings/provider/MarkdownCodeFoldingOptionsProvider.kt
// - xml/impl/src/com/intellij/application/options/editor/XmlCodeFoldingOptionsProvider.java

//! Editor | General | Code Folding. Of the options that IntelliJ's language plugins add, it has those of
//! Markdown and XML.

use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled, Subscription, Window, div, px,
};
use jolt_editor::CodeFoldingSettings;
use jolt_ui::checkbox::CheckBox;
use jolt_ui::combo_box::{ComboBox, ComboBoxEvent};

use crate::form::{Cell, MEDIUM_ROW_GAP, Row, SMALL_GAP, layout};
use crate::text::message;

pub const ID: &str = "editor.preferences.folding";

const BUNDLE: &str = "messages.ApplicationBundle";
const ARROWS: &str = "checkbox.show.code.folding.arrows";
const ALWAYS: &str = "checkbox.show.code.folding.outline.always";
const ON_HOVER: &str = "checkbox.show.code.folding.outline.on.hover";
const BOTTOM_ARROWS: &str = "checkbox.show.bottom.arrows";
const BY_DEFAULT: &str = "label.fold.by.default";

type Option_ = fn(&mut CodeFoldingSettings) -> &mut bool;

const MARKDOWN: &str = "messages.MarkdownBundle";
const XML: &str = "messages.XmlBundle";

/// Options with their texts' keys.
type Options = &'static [(&'static str, Option_)];

/// What is folded in a new editor: each group's title, and the bundle of its options' texts.
const GROUPS: [(&str, &str, &str, Options); 3] = [
    (
        BUNDLE,
        "title.general",
        BUNDLE,
        &[
            ("checkbox.collapse.file.header", |settings| &mut settings.file_header),
            ("checkbox.collapse.title.imports", |settings| &mut settings.imports),
            ("checkbox.collapse.javadoc.comments", |settings| &mut settings.doc_comments),
            ("checkbox.collapse.method.bodies", |settings| &mut settings.methods),
            ("checkbox.collapse.custom.folding.regions", |settings| &mut settings.custom_regions),
        ],
    ),
    (
        MARKDOWN,
        "markdown.settings.name",
        MARKDOWN,
        &[
            ("markdown.code.folding.configurable.collapse.front.matter", |settings| &mut settings.front_matter),
            ("markdown.code.folding.configurable.collapse.links", |settings| &mut settings.links),
            ("markdown.code.folding.configurable.collapse.tables", |settings| &mut settings.tables),
            ("markdown.code.folding.configurable.collapse.code.fences", |settings| &mut settings.code_fences),
        ],
    ),
    (
        "messages.XmlCoreBundle",
        "options.xml.display.name",
        XML,
        &[
            ("checkbox.collapse.xml.tags", |settings| &mut settings.xml_tags),
            ("checkbox.collapse.html.style.attribute", |settings| &mut settings.style_attributes),
            ("checkbox.collapse.entities", |settings| &mut settings.entities),
            ("checkbox.collapse.data.uri", |settings| &mut settings.data_uris),
        ],
    ),
];

/// `CodeFoldingConfigurable`.
pub struct CodeFoldingPage {
    settings: CodeFoldingSettings,
    /// When the arrows show.
    when: Entity<ComboBox>,
    /// The page's width, which the group title's line reaches.
    width: f32,
    /// The width the rows need (the panel's preferred width), from the last layout.
    preferred_width: f32,
    _subscriptions: [Subscription; 1],
}

impl CodeFoldingPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let settings = CodeFoldingSettings::get(cx);
        let items = [ALWAYS, ON_HOVER].map(|key| message(BUNDLE, key, cx)).to_vec();
        let when = cx.new(|cx| ComboBox::new(items, usize::from(settings.arrows_on_hover), cx));
        let subscription = cx.subscribe(&when, |page, _, ComboBoxEvent::Changed(index), cx| {
            page.settings.arrows_on_hover = *index == 1;
            cx.notify();
        });
        Self { settings, when, width: 0., preferred_width: 0., _subscriptions: [subscription] }
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width;
    }

    pub fn preferred_width(&self) -> f32 {
        self.preferred_width
    }

    pub fn is_modified(&self, cx: &App) -> bool {
        self.settings != CodeFoldingSettings::get(cx)
    }

    pub fn apply(&mut self, cx: &mut Context<Self>) {
        cx.set_global(self.settings.clone());
        cx.refresh_windows();
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        *self = Self::new(cx);
        cx.notify();
    }

    fn check(&self, bundle: &str, key: &'static str, option: Option_, enabled: bool, window: &Window, cx: &mut Context<Self>) -> Cell {
        let text = message(bundle, key, cx);
        let width = CheckBox::width(&text, window, cx);
        let page = cx.weak_entity();
        let check = CheckBox::new(key, text.clone(), *option(&mut self.settings.clone())).enabled(enabled);
        let check = check.on_toggle(move |checked, _, cx| {
            page.update(cx, |page, cx| {
                *option(&mut page.settings) = checked;
                cx.notify();
            })
            .ok();
        });
        Cell::checkbox(check, width).searchable(text)
    }
}

impl Render for CodeFoldingPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let arrows = self.check(BUNDLE, ARROWS, |settings| &mut settings.arrows, true, window, cx).gap(SMALL_GAP);
        let when = Cell::combo(self.when.clone(), self.when.read(cx).preferred_width(window, cx));
        let when = when.searchable_items(super::appearance::items(&self.when, cx));
        let bottom = self.check(BUNDLE, BOTTOM_ARROWS, |settings| &mut settings.bottom_arrows, self.settings.arrows, window, cx);
        let by_default = message(BUNDLE, BY_DEFAULT, cx);
        let mut rows = vec![
            Row::new(vec![arrows, when]),
            Row::new(vec![bottom]).indent(1),
            Row::new(vec![Cell::label(by_default.clone(), window, cx).searchable(by_default)]).top_gap(MEDIUM_ROW_GAP),
        ];
        for (i, (title_bundle, title, bundle, options)) in GROUPS.into_iter().enumerate() {
            let group = Row::group(message(title_bundle, title, cx)).indent(1);
            // `groupTopGap = TopGap.NONE`.
            rows.push(if i == 0 { group.top_gap(0.) } else { group });
            for &(key, option) in options {
                rows.push(Row::new(vec![self.check(bundle, key, option, true, window, cx)]).indent(2));
            }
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
    let general = [ARROWS, ALWAYS, ON_HOVER, BOTTOM_ARROWS, BY_DEFAULT].map(|key| (BUNDLE, key));
    let options = GROUPS.into_iter().flat_map(|(title_bundle, title, bundle, options)| {
        std::iter::once((title_bundle, title)).chain(options.iter().map(move |(key, _)| (bundle, *key)))
    });
    general.into_iter().chain(options).map(|(bundle, key)| message(bundle, key, cx)).collect()
}
