// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/stickyLines/configurable/StickyLinesConfigurable.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/stickyLines/configurable/StickyLinesConfigurableUI.kt

//! Editor | General | Sticky Lines, with the languages that Jolt knows parts of.

use std::collections::BTreeSet;

use gpui::{App, Context, Entity, EventEmitter, IntoElement, ParentElement, Render, SharedString, Styled, Subscription, Window, div, px};
use jolt_editor::EditorSettings;
use jolt_editor::settings::STICKY_LINES_RANGE;
use jolt_syntax::Language;
use jolt_ui::checkbox::CheckBox;
use jolt_ui::form::field_width;
use jolt_ui::int_text_field::{self, IntTextField};
use jolt_ui::strings::natural_compare;
use jolt_ui::text_field::{TextField, TextFieldEvent};

use super::GoToPage;
use super::color_scheme::{GENERAL_COLORS, GoToOption};
use super::editor_general::field;
use crate::form::{COLUMNS_GAP, Cell, Row, SMALL_ROW_GAP, layout};
use crate::text::message;

pub const ID: &str = "editor.stickyLines";

const BUNDLE: &str = "messages.ApplicationBundle";
const SHOW: &str = "checkbox.show.sticky.lines";
const LIMIT: &str = "label.show.sticky.lines";
const LANGUAGES: &str = "label.sticky.lines.languages";
const COLORS: &str = "configure.sticky.lines.colors";
/// `ColorAndFontOptions.selectOrEditColor(context, "Sticky Lines//Background", GeneralColorsPage::class.java)`.
const BACKGROUND: GoToOption = GoToOption { page: GENERAL_COLORS, path: "Sticky Lines//Background" };

/// `languageCheckboxList`: by their names.
fn languages() -> Vec<&'static Language> {
    let mut languages: Vec<_> = Language::with_scopes().collect();
    languages.sort_by(|a, b| natural_compare(a.display_name(), b.display_name()));
    languages
}

/// `StickyLinesConfigurableUI`.
pub struct StickyLinesPage {
    shown: bool,
    limit: Entity<TextField>,
    hidden_for: BTreeSet<String>,
    _subscription: Subscription,
}

impl EventEmitter<GoToOption> for StickyLinesPage {}
impl EventEmitter<GoToPage> for StickyLinesPage {}

impl StickyLinesPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let settings = EditorSettings::get(cx);
        let limit = field(&settings.sticky_lines_limit.to_string(), cx);
        let subscription = cx.subscribe(&limit, |_, _, _: &TextFieldEvent, cx| cx.notify());
        Self { shown: settings.sticky_lines, limit, hidden_for: settings.languages_without_sticky_lines, _subscription: subscription }
    }

    /// The settings with the page's, its number if that is one in range.
    fn current(&self, cx: &App) -> EditorSettings {
        let settings = EditorSettings::get(cx);
        let limit = int_text_field::value(&self.limit, Some(&STICKY_LINES_RANGE), cx);
        EditorSettings {
            sticky_lines: self.shown,
            sticky_lines_limit: limit.map_or(settings.sticky_lines_limit, |limit| limit as usize),
            languages_without_sticky_lines: self.hidden_for.clone(),
            ..settings
        }
    }

    pub fn is_modified(&self, cx: &App) -> bool {
        let settings = EditorSettings::get(cx);
        self.current(cx) != settings || int_text_field::is_changed(&self.limit, settings.sticky_lines_limit, cx)
    }

    pub fn apply(&mut self, cx: &mut Context<Self>) {
        let settings = self.current(cx);
        cx.set_global(settings);
        cx.refresh_windows();
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        *self = Self::new(cx);
        cx.notify();
    }

    fn check(
        &self,
        id: &'static str,
        text: SharedString,
        (checked, enabled): (bool, bool),
        set: impl Fn(&mut Self, bool) + 'static,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Cell {
        let width = CheckBox::width(&text, window, cx);
        let page = cx.weak_entity();
        let check = CheckBox::new(id, text.clone(), checked).enabled(enabled).on_toggle(move |checked, _, cx| {
            page.update(cx, |page, cx| {
                set(page, checked);
                cx.notify();
            })
            .ok();
        });
        Cell::checkbox(check, width).searchable(text)
    }
}

impl Render for StickyLinesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = self.shown;
        self.limit.update(cx, |field, cx| field.set_enabled(enabled, cx));
        let show = self.check(SHOW, message(BUNDLE, SHOW, cx), (self.shown, true), |page, on| page.shown = on, window, cx);
        let width = field_width(2, window, cx);
        // IntelliJ doesn't register the page's validators.
        let limit = Cell::field(IntTextField::new(self.limit.clone(), width).without_errors().enabled(enabled), width);
        let label = message(BUNDLE, LANGUAGES, cx);
        let mut rows = vec![
            Row::new(vec![show]),
            Row::labeled(message(BUNDLE, LIMIT, cx), vec![limit]).label_enabled(enabled).indent(1),
            Row::new(vec![Cell::label_enabled(label.clone(), enabled, window, cx).searchable(label)]).indent(1),
        ];
        // Down three columns of one grid (`RowLayout.PARENT_GRID`).
        let languages = languages();
        let mut columns: Vec<Vec<Cell>> = Vec::new();
        for column in languages.chunks(languages.len().div_ceil(3)) {
            let cells = column.iter().map(|language| {
                let name = language.name;
                let set = move |page: &mut Self, on: bool| {
                    if on {
                        page.hidden_for.remove(name)
                    } else {
                        page.hidden_for.insert(name.to_owned())
                    };
                };
                self.check(name, language.display_name().into(), (!self.hidden_for.contains(name), enabled), set, window, cx)
            });
            let mut cells: Vec<Cell> = cells.collect();
            let widest = cells.iter().map(|cell| cell.width).fold(0., f32::max);
            for cell in &mut cells {
                cell.right_gap = Some(widest - cell.width + COLUMNS_GAP);
            }
            columns.push(cells);
        }
        let mut columns: Vec<_> = columns.into_iter().map(Vec::into_iter).collect();
        let row = || Some(columns.iter_mut().filter_map(Iterator::next).collect::<Vec<_>>()).filter(|cells| !cells.is_empty());
        let languages = std::iter::from_fn(row).map(Row::new).collect();
        rows.push(Row::new(vec![Cell::panel(languages, None, window, cx)]).indent(1));
        let to_colors = cx.listener(|_, _: &gpui::ClickEvent, _, cx| cx.emit(BACKGROUND));
        let link = Cell::link("sticky-lines-colors", message(BUNDLE, COLORS, cx), to_colors, window, cx);
        rows.push(Row::new(vec![link]).top_gap(SMALL_ROW_GAP));
        let (form, width, height) = layout(rows, None, window, cx);
        div().w(px(width)).h(px(height)).child(form)
    }
}

/// The page's texts, for the settings search.
pub(crate) fn search_hits(cx: &mut App) -> Vec<SharedString> {
    let texts = [SHOW, LIMIT, LANGUAGES, COLORS].map(|key| message(BUNDLE, key, cx));
    texts.into_iter().chain(languages().into_iter().map(|language| language.display_name().into())).collect()
}
