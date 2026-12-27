// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/xml/breadcrumbs/BreadcrumbsInitializingActivity.kt
// - platform/platform-impl/src/com/intellij/xml/breadcrumbs/ToggleBreadcrumbsAction.java
// - platform/platform-impl/src/com/intellij/xml/breadcrumbs/ToggleBreadcrumbsSettingsAction.java
// - platform/platform-impl/src/com/intellij/openapi/application/impl/islands/IslandsUICustomization.kt (isBreadcrumbsAbove)

//! Which editors have a bar with breadcrumbs, and the actions that show and hide it.

use gpui::{App, AppContext as _, Context, Entity, Pixels, px};
use jolt_editor::{BreadcrumbsPanel, Editor, EditorSettings};
use jolt_settings::TabOptions;
use jolt_syntax::Language;

use super::{EditorArea, TabContent};

pub(crate) const TOGGLE: &str = "EditorToggleShowBreadcrumbs";
const ABOVE: &str = "EditorBreadcrumbsShowAbove";
const BELOW: &str = "EditorBreadcrumbsShowBelow";
const HIDE: &str = "EditorBreadcrumbsHideBoth";
pub(super) const ACTIONS: [&str; 4] = [TOGGLE, ABOVE, BELOW, HIDE];

/// The language that the breadcrumbs of an editor's file are set up by, if it can have any.
pub(crate) fn language_of(editor: &Editor) -> Option<&'static Language> {
    editor.document().syntax()?.language().of_crumbs()
}

/// `ToggleBreadcrumbsAction.isSelected`: whether an editor is to have them; none if it can't.
pub(crate) fn has_breadcrumbs(editor: &Editor, cx: &App) -> Option<bool> {
    let language = language_of(editor)?;
    let by_settings = || EditorSettings::get(cx).breadcrumbs && jolt_settings::shows_breadcrumbs_for(language, cx);
    Some(editor.forced_breadcrumbs().unwrap_or_else(by_settings))
}

/// Whether a choice of where they are is the one there is (`ToggleBreadcrumbsSettingsAction.isSelected`), or none if it isn't one.
pub(crate) fn is_chosen(id: &str, shown: bool, cx: &App) -> Option<bool> {
    let above = EditorSettings::get(cx).breadcrumbs_above;
    Some(match id {
        ABOVE => shown && above,
        BELOW => shown && !above,
        HIDE => !shown,
        _ => return None,
    })
}

/// `isBreadcrumbsAbove`: whether they are above the editors that have them, which moves other things there in all.
pub(super) fn are_above(cx: &App) -> bool {
    let settings = EditorSettings::get(cx);
    settings.breadcrumbs && settings.breadcrumbs_above
}

/// `getTopBorderTakingIntoHeader`, `searchReplaceEmptyTopSpace`: how far a find bar keeps away from what is above, which is
/// `has_component` or only the tabs.
pub(crate) fn room_above_find_bar(has_component: bool, cx: &App) -> Pixels {
    const ROOM: Pixels = px(6.);
    let follows_tabs = TabOptions::get(cx).placement == 0 && !are_above(cx);
    let of_component = if has_component { ROOM } else { px(0.) };
    if follows_tabs { of_component } else { of_component + ROOM }
}

/// The bars, by their editors.
pub(super) type Panels = std::collections::HashMap<gpui::EntityId, Entity<BreadcrumbsPanel>>;

/// `ToggleBreadcrumbsSettingsAction.setSelected`: has editors show them where a choice says, and those of a language at all.
/// Whether it is such a choice.
pub fn place_breadcrumbs(id: &str, language: Option<&Language>, cx: &mut App) -> bool {
    if ![ABOVE, BELOW, HIDE].contains(&id) {
        return false;
    }
    let mut settings = EditorSettings::get(cx);
    settings.breadcrumbs = id != HIDE;
    if id != HIDE {
        settings.breadcrumbs_above = id == ABOVE;
        settings.languages_with_breadcrumbs.extend(language.map(|language| (language.name.to_owned(), true)));
    }
    jolt_settings::set_editor_settings(settings, cx);
    true
}

impl EditorArea {
    /// `reinitBreadcrumbsInAllEditors`: makes the bars that are to show, and drops the others.
    pub(super) fn update_breadcrumbs(&mut self, cx: &mut Context<Self>) {
        let mut before = std::mem::take(&mut self.breadcrumbs);
        for tab in &self.tabs {
            for content in std::iter::once(&tab.content).chain(tab.mirrors.values()) {
                if let TabContent::Editor(editor) = content
                    && has_breadcrumbs(editor.read(cx), cx) == Some(true)
                {
                    let known = before.remove(&editor.entity_id());
                    let panel = known.unwrap_or_else(|| cx.new(|cx| BreadcrumbsPanel::new(editor, cx)));
                    self.breadcrumbs.insert(editor.entity_id(), panel);
                }
            }
        }
    }

    /// The bar of an editor, and whether it is above.
    pub(super) fn breadcrumbs_of(&self, editor: &Entity<Editor>, cx: &App) -> Option<(&Entity<BreadcrumbsPanel>, bool)> {
        Some((self.breadcrumbs.get(&editor.entity_id())?, EditorSettings::get(cx).breadcrumbs_above))
    }

    /// Performs one of [`ACTIONS`].
    pub(super) fn perform_breadcrumbs(&mut self, id: &str, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let Some(shown) = has_breadcrumbs(editor.read(cx), cx) else { return };
        if id == TOGGLE {
            editor.update(cx, |editor, cx| editor.force_breadcrumbs(Some(!shown), cx));
            return cx.notify();
        }
        editor.update(cx, |editor, cx| editor.force_breadcrumbs(None, cx));
        place_breadcrumbs(id, language_of(editor.read(cx)), cx);
        cx.notify();
    }

    /// For the debug port: the bars shown, with the crumb pressed last in brackets.
    pub fn describe_breadcrumbs(&self, cx: &App) -> String {
        let of = |(panel, above): (&Entity<BreadcrumbsPanel>, bool)| {
            let (texts, selected) = panel.read(cx).shown();
            let texts = texts.into_iter().enumerate();
            let texts: Vec<_> = texts.map(|(index, text)| if selected == Some(index) { format!("[{text}]") } else { text }).collect();
            format!("{}: {}", if above { "above" } else { "below" }, texts.join(" > "))
        };
        let content = self.active.and_then(|index| self.tabs.get(index)).map(|tab| &tab.content);
        let bars: Vec<_> = match content {
            Some(TabContent::Editor(editor)) => self.breadcrumbs_of(editor, cx).map(of).into_iter().collect(),
            Some(TabContent::Diff(diff)) => diff.view.read(cx).viewer().read(cx).shown_breadcrumbs(cx).map(of).collect(),
            _ => Vec::new(),
        };
        if bars.is_empty() { "none".into() } else { bars.join("\n") }
    }
}
