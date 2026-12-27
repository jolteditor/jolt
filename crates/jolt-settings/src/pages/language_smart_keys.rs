// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - xml/impl/src/com/intellij/application/options/editor/WebSmartKeysConfigurable.kt
// - json/src/com/intellij/json/editor/JsonSmartKeysConfigurable.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/settings/MarkdownSmartKeysConfigurable.kt
// - plugins/yaml/src/smart/YAMLSmartOptionsProvider.kt

//! The pages below Editor | General | Smart Keys, for one language each.

use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled, Subscription, Window, div, px,
};
use jolt_editor::{ListNumbers, SmartKeysSettings};
use jolt_ui::checkbox::CheckBox;
use jolt_ui::combo_box::{ComboBox, ComboBoxEvent};

use super::language_boxes;
use crate::form::{BUTTON_GROUP_HEADER_BOTTOM_GAP, Cell, Row, layout};
use crate::text::message;

/// An option's place in the settings.
type Place = fn(&mut SmartKeysSettings) -> &mut bool;

/// What a page has, each with the key of its text.
enum Entry {
    Check(&'static str, Place),
    /// A check box that only some of the other options leave enabled.
    CheckIf(&'static str, Place, fn(&SmartKeysSettings) -> bool),
    /// A check box for what Jolt doesn't do yet, with its default.
    Unported(&'static str, bool),
    /// A combo box, with its items and how the chosen one is kept.
    Choice(&'static str, &'static [&'static str], Chosen),
    /// Radio buttons for what Jolt doesn't do yet. The first is the default.
    Radios(&'static str, &'static [&'static str]),
}

/// How a combo box's chosen item is read and set.
struct Chosen {
    get: fn(&SmartKeysSettings) -> usize,
    set: fn(&mut SmartKeysSettings, usize),
}

/// A page's texts and options.
pub struct Language {
    pub id: &'static str,
    bundle: &'static str,
    /// With a title or not.
    groups: &'static [(Option<&'static str>, &'static [Entry])],
}

/// `WebSmartKeysConfigurable`.
pub const WEB: Language = Language {
    id: "editor.preferences.webOptions",
    bundle: "messages.XmlBundle",
    groups: &[
        (
            Some("xml.editor.options.misc.title"),
            &[
                Entry::Check("smart.keys.insert.closing.tag.on.tag.completion", |keys| &mut keys.tags.end_tags),
                Entry::Unported("smart.keys.insert.required.attributes.on.tag.completion", true),
                Entry::Unported("smart.keys.insert.required.subtags.on.tag.completion", true),
                Entry::Unported("smart.keys.start.attribute.on.tag.completion", true),
                Entry::Check("smart.keys.add.quotes.for.attribute.value.on.typing.equal.and.attribute.completion", |keys| {
                    &mut keys.tags.quotes
                }),
                Entry::Check("smart.keys.auto.close.tag.on.typing.less", |keys| &mut keys.tags.close_tags),
                Entry::Check("smart.keys.simultaneous.tags.editing", |keys| &mut keys.tags.same_names),
            ],
        ),
        (
            Some("xml.editor.options.css.title"),
            &[Entry::Check("smart.keys.select.whole.css.identifiers.on.double.click", |keys| &mut keys.tags.whole_css_names)],
        ),
    ],
};

/// `YAMLSmartOptionsProvider`.
pub const YAML: Language = Language {
    id: "editor.preferences.yamlOptions",
    bundle: "messages.YAMLBundle",
    groups: &[(None, &[Entry::Check("yaml.smartkeys.option.paste", |keys| &mut keys.yaml_keys_on_paste)])],
};

/// `JsonSmartKeysConfigurable`.
pub const JSON: Language = Language {
    id: "editor.preferences.jsonOptions",
    bundle: "messages.JsonBundle",
    groups: &[(
        None,
        &[
            Entry::Check("settings.smart.keys.insert.missing.comma.on.enter", |keys| &mut keys.json.comma_on_enter),
            Entry::Check("settings.smart.keys.insert.missing.comma.after.matching.braces.and.quotes", |keys| {
                &mut keys.json.comma_after_pair
            }),
            Entry::Check("settings.smart.keys.automatically.manage.commas.when.pasting.json.fragments", |keys| {
                &mut keys.json.commas_on_paste
            }),
            Entry::Check("settings.smart.keys.escape.text.on.paste.in.string.literals", |keys| &mut keys.json.escape_pasted),
            Entry::Check("settings.smart.keys.automatically.add.quotes.to.property.names.when.typing.comma", |keys| {
                &mut keys.json.quote_names
            }),
            Entry::Check("settings.smart.keys.automatically.add.whitespace.when.typing.comma.after.property.names", |keys| {
                &mut keys.json.space_after_colon
            }),
            Entry::Check("settings.smart.keys.automatically.move.comma.after.the.property.name.if.typed.inside.quotes", |keys| {
                &mut keys.json.colon_out
            }),
            Entry::Check(
                "settings.smart.keys.automatically.move.comma.after.the.property.value.or.array.element.if.inside.quotes",
                |keys| &mut keys.json.comma_out,
            ),
        ],
    )],
};

/// `ListNumberingType`, in its order.
const NUMBERS: [ListNumbers; 3] = [ListNumbers::Sequential, ListNumbers::Ones, ListNumbers::Previous];

/// `MarkdownSmartKeysConfigurable`.
pub const MARKDOWN: Language = Language {
    id: "Settings.Markdown.SmartKeys",
    bundle: "messages.MarkdownBundle",
    groups: &[
        (
            Some("markdown.smart.keys.configurable.tables.group.name"),
            &[
                Entry::Unported("markdown.smart.keys.configurable.tables.reformat.on.type", false),
                Entry::Check("markdown.smart.keys.configurable.tables.insert.html.line.break", |keys| &mut keys.markdown.breaks_in_cells),
                Entry::Check("markdown.smart.keys.configurable.tables.insert.new.row", |keys| &mut keys.markdown.rows_below),
                Entry::Check("markdown.smart.keys.configurable.tables.use.cell.navigation", |keys| &mut keys.markdown.goes_through_cells),
            ],
        ),
        (
            Some("markdown.smart.keys.configurable.lists.group.name"),
            &[
                Entry::Check("markdown.smart.keys.configurable.lists.adjust.indentation.on.type", |keys| &mut keys.markdown.indents_items),
                Entry::Check("markdown.smart.keys.configurable.lists.smart.enter.backspace", |keys| &mut keys.markdown.smart_enter),
                Entry::CheckIf(
                    "markdown.smart.keys.configurable.lists.renumber.lists",
                    |keys| &mut keys.markdown.renumbers,
                    |keys| keys.markdown.numbers != ListNumbers::Previous,
                ),
                Entry::Choice(
                    "markdown.smart.keys.configurable.lists.numbering",
                    &[
                        "markdown.smart.keys.configurable.lists.numbering.sequential",
                        "markdown.smart.keys.configurable.lists.numbering.all.ones",
                        "markdown.smart.keys.configurable.lists.numbering.previous.number",
                    ],
                    Chosen {
                        get: |keys| NUMBERS.iter().position(|numbers| *numbers == keys.markdown.numbers).unwrap_or_default(),
                        set: |keys, index| keys.markdown.numbers = NUMBERS[index],
                    },
                ),
            ],
        ),
        (
            Some("markdown.smart.keys.configurable.other.group.name"),
            &[
                Entry::Unported("markdown.smart.keys.configurable.other.file.drop", true),
                Entry::Radios(
                    "markdown.smart.keys.configurable.emphasis.group.name",
                    &["markdown.smart.keys.configurable.emphasis.asterisks", "markdown.smart.keys.configurable.emphasis.underscores"],
                ),
            ],
        ),
    ],
};

impl Entry {
    /// Copies what the entry stands for.
    fn copy(&self, from: &SmartKeysSettings, to: &mut SmartKeysSettings) {
        match self {
            Self::Check(_, place) | Self::CheckIf(_, place, _) => *place(to) = *place(&mut { *from }),
            Self::Choice(_, _, chosen) => (chosen.set)(to, (chosen.get)(from)),
            Self::Unported(..) | Self::Radios(..) => {}
        }
    }

    /// The keys of its texts.
    fn keys(&self) -> impl Iterator<Item = &'static str> + use<> {
        let (key, items): (_, &'static [&'static str]) = match self {
            Self::Check(key, _) | Self::CheckIf(key, _, _) | Self::Unported(key, _) => (key, &[]),
            Self::Choice(key, items, _) | Self::Radios(key, items) => (key, items),
        };
        std::iter::once(*key).chain(items.iter().copied())
    }
}

impl Language {
    fn entries(&self) -> impl Iterator<Item = &'static Entry> + use<> {
        self.groups.iter().flat_map(|(_, entries)| *entries)
    }

    /// The page's texts, for the settings search.
    pub(crate) fn search_hits(&self, cx: &mut App) -> Vec<SharedString> {
        let keys = self.groups.iter().flat_map(|(title, entries)| title.iter().copied().chain(entries.iter().flat_map(Entry::keys)));
        keys.map(|key| message(self.bundle, key, cx)).collect()
    }
}

pub struct LanguageSmartKeysPage {
    language: &'static Language,
    settings: SmartKeysSettings,
    /// The combo boxes, in the order of the page's choices.
    choices: Vec<Entity<ComboBox>>,
    /// The page's width, which the group titles' lines reach.
    width: f32,
    /// The width the rows need, from the last layout.
    preferred_width: f32,
    _subscriptions: Vec<Subscription>,
}

impl LanguageSmartKeysPage {
    pub fn new(language: &'static Language, cx: &mut Context<Self>) -> Self {
        let settings = SmartKeysSettings::get(cx);
        let (mut choices, mut subscriptions) = (Vec::new(), Vec::new());
        for entry in language.entries() {
            let Entry::Choice(_, items, chosen) = entry else { continue };
            let items = items.iter().map(|key| message(language.bundle, key, cx)).collect();
            let choice = cx.new(|cx| {
                let mut choice = ComboBox::new(items, (chosen.get)(&settings), cx);
                choice.set_default_renderer();
                choice
            });
            subscriptions.push(cx.subscribe(&choice, |page, _, ComboBoxEvent::Changed(index), cx| {
                (chosen.set)(&mut page.settings, *index);
                cx.notify();
            }));
            choices.push(choice);
        }
        Self { language, settings, choices, width: 0., preferred_width: 0., _subscriptions: subscriptions }
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width;
    }

    pub fn preferred_width(&self) -> f32 {
        self.preferred_width
    }

    /// The settings with this page's options as they are on it.
    fn applied(&self, cx: &App) -> SmartKeysSettings {
        let mut settings = SmartKeysSettings::get(cx);
        self.language.entries().for_each(|entry| entry.copy(&self.settings, &mut settings));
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
        let (width, preferred_width) = (self.width, self.preferred_width);
        *self = Self { width, preferred_width, ..Self::new(self.language, cx) };
        cx.notify();
    }

    fn check(&self, key: &'static str, place: Place, enabled: bool, window: &Window, cx: &mut Context<Self>) -> Cell {
        let text = message(self.language.bundle, key, cx);
        let checked = *place(&mut { self.settings });
        let set = move |page: &mut Self, checked| *place(&mut page.settings) = checked;
        language_boxes::check(key, text, None, (checked, enabled), set, window, cx)
    }

    /// A check box or radio button that does nothing yet.
    fn unported(&self, key: &'static str, radio: bool, checked: bool, window: &Window, cx: &mut Context<Self>) -> Cell {
        let text = message(self.language.bundle, key, cx);
        let width = CheckBox::width(&text, window, cx);
        let make = if radio { CheckBox::radio } else { CheckBox::new };
        Cell::checkbox(make(key, text.clone(), checked).unported(), width).searchable(text)
    }

    fn rows(
        &self,
        entry: &Entry,
        choice: &mut impl Iterator<Item = Entity<ComboBox>>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<Row> {
        match *entry {
            Entry::Check(key, place) => vec![Row::new(vec![self.check(key, place, true, window, cx)])],
            Entry::CheckIf(key, place, is_enabled) => {
                let enabled = is_enabled(&self.settings);
                vec![Row::new(vec![self.check(key, place, enabled, window, cx)])]
            }
            Entry::Unported(key, checked) => vec![Row::new(vec![self.unported(key, false, checked, window, cx)])],
            Entry::Choice(key, ..) => {
                let combo = choice.next().expect("a combo box for each choice");
                let width = combo.read(cx).preferred_width(window, cx);
                let cell = Cell::combo(combo.clone(), width).searchable_items(super::appearance::items(&combo, cx));
                vec![Row::labeled(message(self.language.bundle, key, cx), vec![cell])]
            }
            Entry::Radios(key, buttons) => {
                let title = message(self.language.bundle, key, cx);
                let title = Row::new(vec![Cell::label(title.clone(), window, cx).searchable(title).no_bottom_gap()]);
                let buttons =
                    buttons.iter().enumerate().map(|(at, key)| Row::new(vec![self.unported(key, true, at == 0, window, cx)]).indent(1));
                std::iter::once(title.bottom_gap(BUTTON_GROUP_HEADER_BOTTOM_GAP)).chain(buttons).collect()
            }
        }
    }
}

impl Render for LanguageSmartKeysPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows = Vec::new();
        let mut choices = self.choices.clone().into_iter();
        for (title, entries) in self.language.groups {
            let mut own: Vec<_> = entries.iter().flat_map(|entry| self.rows(entry, &mut choices, window, cx)).collect();
            if let Some(title) = title {
                rows.push(Row::group(message(self.language.bundle, title, cx)));
                own = own.into_iter().map(Row::deeper).collect();
            }
            rows.append(&mut own);
        }
        let (form, width, height) = layout(rows, Some(self.width), window, cx);
        if width != self.preferred_width {
            self.preferred_width = width;
            cx.notify();
        }
        div().w(px(width.max(self.width))).h(px(height)).child(form)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn a_page_keeps_its_own_options_only(cx: &mut gpui::TestAppContext) {
        let page = cx.new(|cx| LanguageSmartKeysPage::new(&MARKDOWN, cx));
        cx.update(|cx| {
            let mut settings = SmartKeysSettings::get(cx);
            settings.json.comma_on_enter = false;
            cx.set_global(settings);
            page.update(cx, |page, cx| {
                assert!(!page.is_modified(cx));
                page.settings.markdown.renumbers = true;
                page.choices[0].update(cx, |_, cx| cx.emit(ComboBoxEvent::Changed(1)));
            });
        });
        cx.run_until_parked();
        cx.update(|cx| {
            page.update(cx, |page, cx| {
                assert!(page.is_modified(cx));
                page.apply(cx);
            });
            let settings = SmartKeysSettings::get(cx);
            assert!(settings.markdown.renumbers && !settings.json.comma_on_enter);
            assert_eq!(settings.markdown.numbers, ListNumbers::Ones);
        });
    }
}
