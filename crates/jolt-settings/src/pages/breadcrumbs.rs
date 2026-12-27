// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/xml/breadcrumbs/BreadcrumbsConfigurable.java
// - platform/platform-impl/src/com/intellij/xml/breadcrumbs/BreadcrumbsConfigurableUI.kt
// - platform/platform-impl/src/com/intellij/xml/breadcrumbs/BreadcrumbsUtilEx.java (isBreadcrumbsShownFor)
// - java/java-impl/src/com/intellij/lang/java/JavaBreadcrumbsInfoProvider.java (isShownByDefault)
// - platform/lsp-impl/src/impl/features/documentSymbol/LspFileBreadcrumbsCollector.kt (isShownInEditor)

//! Editor | General | Breadcrumbs, with the languages that Jolt has them for.

use std::collections::BTreeMap;

use gpui::{App, Context, EventEmitter, IntoElement, ParentElement, Render, SharedString, Styled, Window, div, px};
use jolt_editor::EditorSettings;
use jolt_syntax::Language;
use jolt_ui::checkbox::RadioGroup;

use super::color_scheme::{GENERAL_COLORS, GoToOption};
use super::{AppearanceOptions, GoToPage, language_boxes};
use crate::form::{Cell, Row, SMALL_ROW_GAP, layout};
use crate::text::message;

pub const ID: &str = "editor.breadcrumbs";

const BUNDLE: &str = "messages.ApplicationBundle";
const SHOW: &str = "checkbox.show.breadcrumbs";
const PLACEMENT: &str = "label.breadcrumbs.placement";
const ABOVE: &str = "radio.show.breadcrumbs.above";
const BELOW: &str = "radio.show.breadcrumbs.below";
const LANGUAGES: &str = "label.breadcrumbs.languages";
const COLORS: &str = "configure.breadcrumbs.colors";
/// `ColorAndFontOptions.selectOrEditColor(context, "Breadcrumbs//Current", GeneralColorsPage::class.java)`.
const CURRENT: GoToOption = GoToOption { page: GENERAL_COLORS, path: "Breadcrumbs//Current" };

/// `isBreadcrumbsShownFor`: whether files of `language` have them, while they are on.
pub fn shows_breadcrumbs_for(language: &Language, cx: &App) -> bool {
    let chosen = EditorSettings::get(cx).languages_with_breadcrumbs.get(language.name).copied();
    chosen.unwrap_or_else(|| {
        let bar = cx.try_global::<AppearanceOptions>().cloned().unwrap_or_default();
        match language.name {
            "json" | "xml" | "html" | "yaml" | "python" | "markdown" => false,
            "java" => !bar.members_in_navigation_bar,
            // Those that get theirs from a language server in IntelliJ.
            _ => !(bar.navigation_bar && bar.members_in_navigation_bar),
        }
    })
}

fn languages() -> Vec<&'static Language> {
    language_boxes::sorted(Language::with_crumbs())
}

/// `BreadcrumbsConfigurableUI`.
pub struct BreadcrumbsPage {
    shown: bool,
    above: bool,
    languages: BTreeMap<&'static str, bool>,
}

impl EventEmitter<GoToOption> for BreadcrumbsPage {}
impl EventEmitter<GoToPage> for BreadcrumbsPage {}

impl BreadcrumbsPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let settings = EditorSettings::get(cx);
        let languages = languages().into_iter().map(|language| (language.name, shows_breadcrumbs_for(language, cx))).collect();
        Self { shown: settings.breadcrumbs, above: settings.breadcrumbs_above, languages }
    }

    pub fn is_modified(&self, cx: &App) -> bool {
        let settings = EditorSettings::get(cx);
        let is_changed = |language: &&Language| self.languages.get(language.name) != Some(&shows_breadcrumbs_for(language, cx));
        (self.shown, self.above) != (settings.breadcrumbs, settings.breadcrumbs_above) || languages().iter().any(is_changed)
    }

    /// All languages are chosen from then on, none follows the navigation bar any more.
    pub fn apply(&mut self, cx: &mut Context<Self>) {
        let mut settings = EditorSettings::get(cx);
        (settings.breadcrumbs, settings.breadcrumbs_above) = (self.shown, self.above);
        settings.languages_with_breadcrumbs = self.languages.iter().map(|(language, shown)| ((*language).to_owned(), *shown)).collect();
        cx.set_global(settings);
        cx.refresh_windows();
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        *self = Self::new(cx);
        cx.notify();
    }
}

impl Render for BreadcrumbsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = self.shown;
        let show = language_boxes::check(
            SHOW,
            message(BUNDLE, SHOW, cx),
            None,
            (self.shown, true),
            |page: &mut Self, on| page.shown = on,
            window,
            cx,
        );
        let group = RadioGroup::default();
        let placements = [(ABOVE, true), (BELOW, false)].map(|(key, above)| {
            let set = move |page: &mut Self, _| page.above = above;
            language_boxes::check(key, message(BUNDLE, key, cx), Some(&group), (self.above == above, enabled), set, window, cx)
        });
        let label = message(BUNDLE, LANGUAGES, cx);
        let boxes = languages().into_iter().map(|language| {
            let (name, shown) = (language.name, self.languages.get(language.name) == Some(&true));
            let set = move |page: &mut Self, on| _ = page.languages.insert(name, on);
            language_boxes::check(name, language.display_name().into(), None, (shown, enabled), set, window, cx)
        });
        let boxes = boxes.collect();
        let to_colors = cx.listener(|_, _: &gpui::ClickEvent, _, cx| cx.emit(CURRENT));
        let link = Cell::link("breadcrumbs-colors", message(BUNDLE, COLORS, cx), to_colors, window, cx);
        let rows = vec![
            Row::new(vec![show]),
            Row::labeled(message(BUNDLE, PLACEMENT, cx), placements.into()).label_enabled(enabled).indent(1),
            Row::new(vec![Cell::label_enabled(label.clone(), enabled, window, cx).searchable(label)]).indent(1),
            Row::new(vec![language_boxes::columns(boxes, window, cx)]).indent(1),
            Row::new(vec![link]).top_gap(SMALL_ROW_GAP),
        ];
        let (form, width, height) = layout(rows, None, window, cx);
        div().w(px(width)).h(px(height)).child(form)
    }
}

/// The page's texts, for the settings search.
pub(crate) fn search_hits(cx: &mut App) -> Vec<SharedString> {
    let texts = [SHOW, PLACEMENT, ABOVE, BELOW, LANGUAGES, COLORS].map(|key| message(BUNDLE, key, cx));
    texts.into_iter().chain(languages().into_iter().map(|language| language.display_name().into())).collect()
}
