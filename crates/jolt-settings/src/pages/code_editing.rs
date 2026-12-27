// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lang-impl/src/com/intellij/application/options/editor/EditorOptionsPanel.kt (EditorCodeEditingConfigurable) in intellij-community.

//! Editor | General | Code Editing: what is highlighted at the caret, documentation on hover, renaming and the error stripe.

use std::ops::RangeInclusive;

use gpui::{App, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled, Subscription, Window, div, px};
use jolt_editor::{CodeEditingSettings, InspectionWidget};
use jolt_ui::checkbox::CheckBox;
use jolt_ui::combo_box::{ComboBox, ComboBoxEvent};
use jolt_ui::form::field_width;
use jolt_ui::int_text_field::{self, IntTextField};
use jolt_ui::text_field::{TextField, TextFieldEvent};

use super::editor_general::{combo, field, unported};
use crate::form::{BUTTON_GROUP_HEADER_BOTTOM_GAP, Cell, Row, SMALL_GAP, SMALL_ROW_GAP, layout};
use crate::text::message;

pub const ID: &str = "preferences.editor.code.editing";

const BUNDLE: &str = "messages.ApplicationBundle";
/// `columns(4)`.
const COLUMNS: usize = 4;
/// `DaemonCodeAnalyzerSettings.autoReparseDelay`'s default.
const REPARSE_DELAY: &str = "300";
const NEXT_ERROR: [&str; 2] = ["combobox.next.error.action.goes.to.errors", "combobox.next.error.action.goes.to.all.problems"];

/// `EditorCodeEditingConfigurable`.
pub struct CodeEditingPage {
    settings: CodeEditingSettings,
    mark_height: Entity<TextField>,
    reparse_delay: Entity<TextField>,
    tooltip_delay: Entity<TextField>,
    next_error: Entity<ComboBox>,
    /// The page's width, which the group titles' lines reach.
    width: f32,
    /// The width the rows need (the panel's preferred width), from the last layout.
    preferred_width: f32,
    _subscriptions: Vec<Subscription>,
}

impl CodeEditingPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let settings = CodeEditingSettings::get(cx);
        let mark_height = field(&settings.mark_height.to_string(), cx);
        let tooltip_delay = field(&settings.tooltip_delay.to_string(), cx);
        let next_error = combo(NEXT_ERROR, usize::from(!InspectionWidget::get(cx).errors_first), cx);
        let mut subscriptions = [&mark_height, &tooltip_delay]
            .map(|field| cx.subscribe(field, |_, _, _: &TextFieldEvent, cx| cx.notify()))
            .into_iter()
            .collect::<Vec<_>>();
        subscriptions.push(cx.subscribe(&next_error, |_, _, ComboBoxEvent::Changed(_), cx| cx.notify()));
        Self {
            settings,
            mark_height,
            reparse_delay: field(REPARSE_DELAY, cx),
            tooltip_delay,
            next_error,
            width: 0.,
            preferred_width: 0.,
            _subscriptions: subscriptions,
        }
    }

    /// The page's settings, with the numbers from their fields if they are ones.
    fn current(&self, cx: &App) -> CodeEditingSettings {
        CodeEditingSettings {
            mark_height: int_text_field::value(&self.mark_height, None, cx)
                .and_then(|height| height.try_into().ok())
                .unwrap_or(self.settings.mark_height),
            tooltip_delay: int_text_field::value(&self.tooltip_delay, Some(&tooltip_delays()), cx)
                .map_or(self.settings.tooltip_delay, |delay| delay as u32),
            ..self.settings
        }
    }

    fn errors_first(&self, cx: &App) -> bool {
        self.next_error.read(cx).selected() == 0
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width;
    }

    pub fn preferred_width(&self) -> f32 {
        self.preferred_width
    }

    pub fn is_modified(&self, cx: &App) -> bool {
        let settings = CodeEditingSettings::get(cx);
        self.current(cx) != settings
            || int_text_field::is_changed(&self.mark_height, settings.mark_height, cx)
            || int_text_field::is_changed(&self.tooltip_delay, settings.tooltip_delay, cx)
            || self.errors_first(cx) != InspectionWidget::get(cx).errors_first
    }

    pub fn apply(&mut self, cx: &mut Context<Self>) {
        self.settings = self.current(cx);
        cx.set_global(self.settings);
        let errors_first = self.errors_first(cx);
        InspectionWidget::change(cx, |setting| setting.errors_first = errors_first);
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        let (width, preferred_width) = (self.width, self.preferred_width);
        *self = Self { width, preferred_width, ..Self::new(cx) };
        cx.notify();
    }

    /// A check box of one of the page's options.
    fn check(&self, key: &'static str, option: fn(&mut CodeEditingSettings) -> &mut bool, window: &Window, cx: &mut Context<Self>) -> Cell {
        let text = message(BUNDLE, key, cx);
        let width = CheckBox::width(&text, window, cx);
        let page = cx.weak_entity();
        let checked = *option(&mut self.settings.clone());
        let check = CheckBox::new(key, text.clone(), checked).on_toggle(move |checked, _, cx| {
            page.update(cx, |page, cx| {
                *option(&mut page.settings) = checked;
                cx.notify();
            })
            .ok();
        });
        Cell::checkbox(check, width).searchable(text)
    }
}

/// `EditorSettingsExternalizable.TOOLTIPS_DELAY_RANGE`.
fn tooltip_delays() -> RangeInclusive<i32> {
    let delays = CodeEditingSettings::TOOLTIP_DELAYS;
    *delays.start() as i32..=*delays.end() as i32
}

impl Render for CodeEditingPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label = |key: &str, cx: &mut Context<Self>| message(BUNDLE, key, cx);
        let group = |key: &str, cx: &mut Context<Self>| Row::group(message(BUNDLE, key, cx));
        let number = |key: &str,
                      field: &Entity<TextField>,
                      range: Option<RangeInclusive<i32>>,
                      ported: bool,
                      suffix: &str,
                      cx: &mut Context<Self>| {
            let width = field_width(COLUMNS, window, cx);
            let mut number = IntTextField::new(field.clone(), width);
            if let Some(range) = range {
                number = number.range(range);
            }
            let cell = Cell::field(number, width).gap(SMALL_GAP);
            let cell = if ported { cell } else { cell.unported() };
            let suffix = message(BUNDLE, suffix, cx);
            Row::labeled(message(BUNDLE, key, cx), vec![cell, Cell::label(suffix, window, cx)])
        };
        let next_error = &self.next_error;
        let next_error = Cell::combo(next_error.clone(), next_error.read(cx).preferred_width(window, cx))
            .searchable_items(super::appearance::items(next_error, cx));
        let rows = vec![
            group("group.brace.highlighting", cx),
            Row::new(vec![self.check("checkbox.highlight.matched.brace", |it| &mut it.matched_brace, window, cx)]).indent(1),
            Row::new(vec![self.check("checkbox.highlight.current.scope", |it| &mut it.current_scope, window, cx)]).indent(1),
            Row::new(vec![self.check("checkbox.highlight.usages.of.element.at.caret", |it| &mut it.usages_at_caret, window, cx)]).indent(1),
            group("group.quick.documentation", cx),
            Row::new(vec![self.check("editor.options.quick.doc.on.mouse.hover", |it| &mut it.documentation_on_hover, window, cx)])
                .indent(1),
            group("group.refactorings", cx),
            Row::new(vec![Cell::label(label("radiogroup.rename.local.variables", cx), window, cx).no_bottom_gap()])
                .bottom_gap(BUTTON_GROUP_HEADER_BOTTOM_GAP)
                .indent(1),
            Row::new(vec![unported("radiobutton.rename.local.variables.inplace", true, true, true, window, cx)]).indent(2),
            Row::new(vec![unported("radiobutton.rename.local.variables.in.dialog", true, false, true, window, cx)])
                .bottom_gap(SMALL_ROW_GAP)
                .indent(2),
            Row::new(vec![unported("checkbox.rename.local.variables.preselect", false, true, true, window, cx)]).indent(1),
            Row::new(vec![unported("checkbox.show.inline.dialog.on.local.variable.references", false, true, true, window, cx)]).indent(1),
            group("group.error.highlighting", cx),
            number(
                "editbox.error.stripe.mark.min.height",
                &self.mark_height,
                None,
                true,
                "editbox.error.stripe.mark.min.height.pixels.suffix",
                cx,
            )
            .independent()
            .indent(1),
            number("editbox.autoreparse.delay", &self.reparse_delay, None, false, "editbox.autoreparse.delay.ms.suffix", cx)
                .independent()
                .indent(1),
            Row::labeled(label("combobox.next.error.action.goes.to.label", cx), vec![next_error]).independent().indent(1),
            group("group.editor.tooltips", cx),
            number("editor.options.tooltip.delay", &self.tooltip_delay, Some(tooltip_delays()), true, "editor.options.ms", cx).indent(1),
        ];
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
    const KEYS: &[&str] = &[
        "group.brace.highlighting",
        "checkbox.highlight.matched.brace",
        "checkbox.highlight.current.scope",
        "checkbox.highlight.usages.of.element.at.caret",
        "group.quick.documentation",
        "editor.options.quick.doc.on.mouse.hover",
        "group.refactorings",
        "radiogroup.rename.local.variables",
        "radiobutton.rename.local.variables.inplace",
        "radiobutton.rename.local.variables.in.dialog",
        "checkbox.rename.local.variables.preselect",
        "checkbox.show.inline.dialog.on.local.variable.references",
        "group.error.highlighting",
        "editbox.error.stripe.mark.min.height",
        "editbox.autoreparse.delay",
        "combobox.next.error.action.goes.to.label",
        "group.editor.tooltips",
        "editor.options.tooltip.delay",
    ];
    KEYS.iter().copied().chain(NEXT_ERROR).map(|key| message(BUNDLE, key, cx)).collect()
}
