// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/application/options/editor/completion/CompletionConfigurable.kt
// - platform/lang-impl/src/com/intellij/application/options/CodeCompletionConfigurable.kt
// - platform/lang-impl/src/com/intellij/codeInsight/completion/command/configuration/CommandCompletionConfigurable.kt

//! Editor | General | Code Completion: the page with links to its children (`CompletionConfigurable`), and
//! Popup, the options of the list of suggestions (`CodeCompletionConfigurable`). The options that
//! IntelliJ's language plugins add aren't there.

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement, Render, SharedString, Styled, Subscription, Window,
    div, px,
};
use jolt_editor::CompletionSettings;
use jolt_ui::badge::Badge;
use jolt_ui::checkbox::{CheckBox, RadioGroup};
use jolt_ui::form::{context_help_for, field_width};
use jolt_ui::int_text_field::{self, IntTextField};
use jolt_ui::name_matcher::MatchingMode;
use jolt_ui::popup_menu::ActionShortcuts;
use jolt_ui::text_field::{TextField, TextFieldEvent};

use crate::form::{BUTTON_GROUP_HEADER_BOTTOM_GAP, COMMENT_GAP, Cell, Row, SMALL_GAP, SMALL_ROW_GAP, layout};
use crate::text::{control_text, message};

pub const ID: &str = "editor.preferences.completion";
pub const POPUP_ID: &str = "editor.preferences.completion.popup";
pub const INLINE_ID: &str = "editor.preferences.completion.inline";

const APPLICATION: &str = "messages.ApplicationBundle";
const COMPLETION: &str = "messages.CompletionBundle";
const IDE: &str = "messages.IdeBundle";
const CODE_INSIGHT: &str = "messages.CodeInsightBundle";

/// `IdeUICustomization.getSelectAutopopupByCharsText`.
const SELECT_BY_CHARACTERS: &str = "ui.customization.select.auto.popup.by.chars.text";

/// `CodeInsightSettings.JAVADOC_INFO_DELAY_RANGE` and `PARAMETER_INFO_DELAY_RANGE`.
const DELAY: std::ops::RangeInclusive<i32> = 0..=5000;

/// A link to another page was clicked (`Settings.select`).
pub struct GoToPage(pub &'static str);

/// `CompletionConfigurable`.
pub struct CompletionPage;

impl EventEmitter<GoToPage> for CompletionPage {}

impl Render for CompletionPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows = vec![Row::new(vec![Cell::label(message(COMPLETION, "completion.description.label", cx), window, cx)])];
        for (id, key) in [(POPUP_ID, "title.code.completion.popup"), (INLINE_ID, "title.code.completion.inline")] {
            let link = Cell::link(id, message(APPLICATION, key, cx), cx.listener(move |_, _, _, cx| cx.emit(GoToPage(id))), window, cx);
            rows.push(Row::new(vec![link]).indent(1));
        }
        let (form, width, height) = layout(rows, None, window, cx);
        div().w(px(width)).h(px(height)).child(form)
    }
}

/// `CodeCompletionConfigurable`.
pub struct CompletionPopupPage {
    settings: CompletionSettings,
    /// Which of the "Match case" radio buttons is chosen, which stays so while case doesn't count.
    all_letters: bool,
    documentation_delay: Entity<TextField>,
    parameter_info_delay: Entity<TextField>,
    /// The page's width, which the group titles' lines reach.
    width: f32,
    /// The width the rows need (the panel's preferred width), from the last layout.
    preferred_width: f32,
    _subscriptions: Vec<Subscription>,
}

impl CompletionPopupPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let settings = CompletionSettings::get(cx);
        let mut field = |value: u64| {
            cx.new(|cx| {
                let mut field = TextField::new(cx);
                field.set_text(&value.to_string(), cx);
                field
            })
        };
        let documentation_delay = field(settings.documentation_delay_ms);
        let parameter_info_delay = field(settings.parameter_info_delay_ms);
        let subscriptions = [&documentation_delay, &parameter_info_delay]
            .map(|field| cx.subscribe(field, |_, _, _: &TextFieldEvent, cx| cx.notify()))
            .into();
        Self {
            all_letters: settings.case == MatchingMode::MatchCase,
            settings,
            documentation_delay,
            parameter_info_delay,
            width: 0.,
            preferred_width: 0.,
            _subscriptions: subscriptions,
        }
    }

    /// The page's settings, the delays from their fields if those are numbers in range.
    fn current(&self, cx: &App) -> CompletionSettings {
        let delay = |field: &Entity<TextField>| int_text_field::value(field, Some(&DELAY), cx).map(|delay| delay as u64);
        let current = CompletionSettings::get(cx);
        CompletionSettings {
            documentation_delay_ms: delay(&self.documentation_delay).unwrap_or(current.documentation_delay_ms),
            parameter_info_delay_ms: delay(&self.parameter_info_delay).unwrap_or(current.parameter_info_delay_ms),
            limits: current.limits,
            ..self.settings.clone()
        }
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width;
    }

    pub fn preferred_width(&self) -> f32 {
        self.preferred_width
    }

    pub fn is_modified(&self, cx: &App) -> bool {
        let settings = CompletionSettings::get(cx);
        self.current(cx) != settings
            || int_text_field::is_changed(&self.documentation_delay, settings.documentation_delay_ms, cx)
            || int_text_field::is_changed(&self.parameter_info_delay, settings.parameter_info_delay_ms, cx)
    }

    pub fn apply(&mut self, cx: &mut Context<Self>) {
        let settings = self.current(cx);
        self.settings = settings.clone();
        cx.set_global(settings);
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        *self = Self::new(cx);
        cx.notify();
    }

    fn matches_case(&self) -> bool {
        self.settings.case != MatchingMode::IgnoreCase
    }

    fn set_case(&mut self, matches: bool, all_letters: bool) {
        self.all_letters = all_letters;
        self.settings.case = match (matches, all_letters) {
            (false, _) => MatchingMode::IgnoreCase,
            (true, false) => MatchingMode::FirstLetter,
            (true, true) => MatchingMode::MatchCase,
        };
    }

    /// A check box, or a radio button of `group`, that sets something of the page.
    #[allow(clippy::too_many_arguments)]
    fn toggle(
        &self,
        (bundle, key): (&str, &'static str),
        group: Option<&RadioGroup>,
        checked: bool,
        enabled: bool,
        set: fn(&mut Self, bool),
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Cell {
        let text = control_text(bundle, key, cx);
        let width = CheckBox::width(&text, window, cx);
        let page = cx.weak_entity();
        let check = match group {
            Some(group) => CheckBox::radio(key, text.clone(), checked).in_group(group),
            None => CheckBox::new(key, text.clone(), checked),
        };
        let check = check.enabled(enabled).on_toggle(move |checked, _, cx| {
            page.update(cx, |page, cx| {
                set(page, checked);
                cx.notify();
            })
            .ok();
        });
        Cell::checkbox(check, width).searchable(text)
    }

    fn checkbox(&self, key: &'static str, checked: bool, set: fn(&mut Self, bool), window: &Window, cx: &mut Context<Self>) -> Cell {
        self.toggle((APPLICATION, key), None, checked, true, set, window, cx)
    }
}

/// A shortcut beside an option (`commentRight(getFirstKeyboardShortcutText(…))`).
fn with_shortcut(cell: Cell, action: &str, window: &Window, cx: &App) -> Vec<Cell> {
    let comment = ActionShortcuts::text(action, cx).map(|text| Cell::comment_right(&text, window, cx));
    std::iter::once(cell.gap(COMMENT_GAP)).chain(comment).collect()
}

impl Render for CompletionPopupPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = self.settings.clone();
        let delay_width = field_width(4, window, cx);
        self.documentation_delay.update(cx, |field, cx| field.set_enabled(settings.documentation, cx));
        self.parameter_info_delay.update(cx, |field, cx| field.set_enabled(settings.parameter_info, cx));
        let matches_case = self.matches_case();
        let letters = RadioGroup::default();
        let milliseconds = message(APPLICATION, "editbox.ms", cx);
        let basic =
            self.checkbox("checkbox.autocomplete.basic", settings.insert_single, |page, on| page.settings.insert_single = on, window, cx);
        let smart = self.checkbox(
            "checkbox.autocomplete.smart.type",
            settings.insert_single_smart,
            |page, on| page.settings.insert_single_smart = on,
            window,
            cx,
        );
        let commands_help = message(CODE_INSIGHT, "options.command.completion.display.comment", cx);
        let read_only_text = message(CODE_INSIGHT, "options.command.completion.enabled.read.only.files", cx);
        let read_only_width = CheckBox::width(&read_only_text, window, cx);
        let read_only = CheckBox::new("read-only-commands", read_only_text.clone(), true).enabled(settings.commands);
        let beta = Badge::beta(cx);
        let beta_width = beta.width(window, cx);
        let rows = vec![
            Row::new(vec![Cell::label(message(APPLICATION, "completion.description", cx), window, cx)]).bottom_gap(SMALL_ROW_GAP),
            Row::new(vec![
                self.checkbox("completion.option.match.case", matches_case, |page, on| page.set_case(on, page.all_letters), window, cx),
                self.toggle(
                    (APPLICATION, "completion.option.first.letter.only"),
                    Some(&letters),
                    !self.all_letters,
                    matches_case,
                    |page, _| page.set_case(true, false),
                    window,
                    cx,
                ),
                self.toggle(
                    (APPLICATION, "completion.option.all.letters"),
                    Some(&letters),
                    self.all_letters,
                    matches_case,
                    |page, _| page.set_case(true, true),
                    window,
                    cx,
                ),
            ]),
            Row::new(vec![Cell::label(message(APPLICATION, "label.autocomplete.when.only.one.choice", cx), window, cx).no_bottom_gap()])
                .bottom_gap(BUTTON_GROUP_HEADER_BOTTOM_GAP),
            Row::new(with_shortcut(basic, "CodeCompletion", window, cx)).indent(1),
            Row::new(with_shortcut(smart, "SmartTypeCompletion", window, cx)).indent(1),
            Row::new(vec![self.checkbox(
                "completion.option.sort.suggestions.alphabetically",
                settings.sort_by_name,
                |page, on| page.settings.sort_by_name = on,
                window,
                cx,
            )]),
            Row::new(vec![self.checkbox(
                "editbox.auto.complete",
                settings.auto_popup,
                |page, on| page.settings.auto_popup = on,
                window,
                cx,
            )]),
            Row::new(vec![self.toggle(
                (IDE, SELECT_BY_CHARACTERS),
                None,
                settings.select_by_characters,
                settings.auto_popup,
                |page, on| page.settings.select_by_characters = on,
                window,
                cx,
            )])
            .indent(1),
            Row::new(vec![
                self.checkbox(
                    "editbox.autopopup.javadoc.in",
                    settings.documentation,
                    |page, on| page.settings.documentation = on,
                    window,
                    cx,
                )
                .gap(SMALL_GAP),
                Cell::field(
                    IntTextField::new(self.documentation_delay.clone(), delay_width)
                        .range(DELAY)
                        .keyboard_step(100)
                        .enabled(settings.documentation),
                    delay_width,
                )
                .gap(SMALL_GAP),
                Cell::label(milliseconds.clone(), window, cx),
            ]),
            Row::new(vec![self.checkbox(
                "completion.option.insert.parentheses",
                settings.parentheses,
                |page, on| page.settings.parentheses = on,
                window,
                cx,
            )]),
            // `CommandCompletionConfigurable`, where language plugins have theirs (`CodeCompletionConfigurableEP`).
            Row::group(message(CODE_INSIGHT, "options.command.completion.display.name", cx)),
            Row::new(vec![
                self.toggle(
                    (CODE_INSIGHT, "options.command.completion.enabled"),
                    None,
                    settings.commands,
                    true,
                    |page, on| page.settings.commands = on,
                    window,
                    cx,
                )
                .gap(SMALL_GAP),
                Cell::icon(context_help_for("command-completion-help", commands_help, window, cx)),
            ])
            .indent(1),
            Row::new(vec![self.toggle(
                (CODE_INSIGHT, "options.command.completion.show.group"),
                None,
                settings.commands_as_group,
                settings.commands,
                |page, on| page.settings.commands_as_group = on,
                window,
                cx,
            )])
            .indent(2),
            Row::new(vec![
                Cell::checkbox(read_only.unported(), read_only_width).gap(SMALL_GAP).searchable(read_only_text),
                Cell::icon_of(beta, beta_width),
            ])
            .indent(2),
            Row::group(message(APPLICATION, "title.parameter.info", cx)),
            Row::new(vec![self.checkbox(
                "editbox.complete.with.parameters",
                settings.parameter_names,
                |page, on| page.settings.parameter_names = on,
                window,
                cx,
            )])
            .indent(1),
            Row::new(vec![
                self.checkbox("editbox.autopopup.in", settings.parameter_info, |page, on| page.settings.parameter_info = on, window, cx)
                    .gap(SMALL_GAP),
                Cell::field(
                    IntTextField::new(self.parameter_info_delay.clone(), delay_width)
                        .range(DELAY)
                        .keyboard_step(100)
                        .enabled(settings.parameter_info),
                    delay_width,
                )
                .gap(SMALL_GAP),
                Cell::label(milliseconds, window, cx),
            ])
            .indent(1),
            Row::new(vec![self.checkbox(
                "checkbox.show.full.signatures",
                settings.full_signatures,
                |page, on| page.settings.full_signatures = on,
                window,
                cx,
            )])
            .indent(1),
        ];
        let (form, width, height) = layout(rows, Some(self.width), window, cx);
        if width != self.preferred_width {
            self.preferred_width = width;
            cx.notify();
        }
        div().w(px(width.max(self.width))).h(px(height)).child(form)
    }
}

/// The parent page's texts, for the settings search.
pub(crate) fn search_hits(cx: &mut App) -> Vec<SharedString> {
    let links = ["title.code.completion.popup", "title.code.completion.inline"];
    let mut hits = vec![message(COMPLETION, "completion.description.label", cx)];
    hits.extend(links.map(|key| message(APPLICATION, key, cx)));
    hits
}

/// The Popup page's texts, for the settings search.
pub(crate) fn popup_search_hits(cx: &mut App) -> Vec<SharedString> {
    const KEYS: &[&str] = &[
        "completion.description",
        "completion.option.match.case",
        "completion.option.first.letter.only",
        "completion.option.all.letters",
        "label.autocomplete.when.only.one.choice",
        "checkbox.autocomplete.basic",
        "checkbox.autocomplete.smart.type",
        "completion.option.sort.suggestions.alphabetically",
        "editbox.auto.complete",
        "editbox.autopopup.javadoc.in",
        "editbox.ms",
        "completion.option.insert.parentheses",
        "title.parameter.info",
        "editbox.complete.with.parameters",
        "editbox.autopopup.in",
        "checkbox.show.full.signatures",
    ];
    let mut hits: Vec<SharedString> = KEYS.iter().map(|key| message(APPLICATION, key, cx)).collect();
    hits.push(message(IDE, SELECT_BY_CHARACTERS, cx));
    let commands = ["display.name", "enabled", "show.group", "enabled.read.only.files"];
    hits.extend(commands.map(|key| message(CODE_INSIGHT, &format!("options.command.completion.{key}"), cx)));
    hits
}
