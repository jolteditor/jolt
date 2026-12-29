// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/EditorToggleDecorationAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/ToggleShowWhitespacesAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/ToggleShowLineNumbersAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/ToggleShowGutterIconsAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/ToggleShowIndentLinesAction.java
// - platform/diff-impl/src/com/intellij/diff/tools/util/base/TextDiffSettingsHolder.kt (PlaceSettings)

//! What View > Active Editor shows and hides, in one editor only.

use super::*;

/// What an editor shows besides its text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Decorations {
    pub whitespaces: bool,
    pub line_numbers: bool,
    pub gutter_icons: bool,
    pub indent_guides: bool,
}

impl Decorations {
    /// What a toggle shows or hides, by its action.
    pub fn option(&mut self, action: &str) -> Option<&mut bool> {
        Some(match action {
            "EditorToggleShowWhitespaces" => &mut self.whitespaces,
            "EditorToggleShowLineNumbers" => &mut self.line_numbers,
            "EditorToggleShowGutterIcons" => &mut self.gutter_icons,
            "EditorToggleShowIndentLines" => &mut self.indent_guides,
            _ => return None,
        })
    }
}

/// The choices made for one editor, which the settings don't change any more (`SettingsImpl`).
#[derive(Default)]
pub(super) struct OwnDecorations {
    whitespaces: Option<bool>,
    line_numbers: Option<bool>,
    gutter_icons: Option<bool>,
    pub(super) indent_guides: Option<bool>,
}

impl Editor {
    pub fn decorations(&self, cx: &App) -> Decorations {
        let (own, settings) = (&self.own_decorations, EditorSettings::get(cx));
        if self.kind == EditorKind::Diff {
            // A comparison has settings of its own.
            return Decorations {
                whitespaces: own.whitespaces.unwrap_or(false),
                line_numbers: own.line_numbers.unwrap_or(true),
                gutter_icons: own.gutter_icons.unwrap_or(false),
                indent_guides: own.indent_guides.unwrap_or(false),
            };
        }
        let is_template = matches!(self.kind, EditorKind::Template | EditorKind::Viewer | EditorKind::Console);
        let is_sample = self.kind == EditorKind::Sample;
        let is_example = self.kind == EditorKind::Example || is_sample;
        Decorations {
            whitespaces: own.whitespaces.unwrap_or(settings.whitespaces || is_example),
            line_numbers: own.line_numbers.unwrap_or(settings.line_numbers && !is_template && !is_sample),
            gutter_icons: own.gutter_icons.unwrap_or(settings.gutter_icons && !is_template && !is_sample),
            indent_guides: own.indent_guides.unwrap_or(settings.indent_guides && !is_template && !is_example),
        }
    }

    /// Chooses them for this editor.
    pub fn set_decorations(&mut self, decorations: Decorations, cx: &mut Context<Self>) {
        let Decorations { whitespaces, line_numbers, gutter_icons, indent_guides } = decorations;
        self.own_decorations = OwnDecorations {
            whitespaces: Some(whitespaces),
            line_numbers: Some(line_numbers),
            gutter_icons: Some(gutter_icons),
            indent_guides: Some(indent_guides),
        };
        cx.notify();
    }

    /// Shows or hides what the toggle `id` is for. Whether it is one of these.
    pub fn show_decoration(&mut self, id: &str, shown: bool, cx: &mut Context<Self>) -> bool {
        let own = &mut self.own_decorations;
        let own = match id {
            "EditorToggleShowWhitespaces" => &mut own.whitespaces,
            "EditorToggleShowLineNumbers" => &mut own.line_numbers,
            "EditorToggleShowGutterIcons" => &mut own.gutter_icons,
            "EditorToggleShowIndentLines" => &mut own.indent_guides,
            _ => return false,
        };
        *own = Some(shown);
        cx.notify();
        true
    }

    /// Performs `id` if it is one of these toggles.
    pub(super) fn toggle_decoration(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let shown = self.decorations(cx).option(id).map(|shown| *shown);
        shown.is_some_and(|shown| self.show_decoration(id, !shown, cx))
    }
}
