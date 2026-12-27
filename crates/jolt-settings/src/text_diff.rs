// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/src/com/intellij/diff/tools/util/base/TextDiffSettingsHolder.kt
// - platform/diff-impl/src/com/intellij/diff/tools/util/base/IgnorePolicy.java
// - platform/diff-impl/src/com/intellij/diff/tools/util/base/HighlightPolicy.java

//! What comparisons show, and what counts as a difference, which their own menus choose.

use gpui::{App, Global};
use jolt_editor::Decorations;
use serde_json::{Map, Value, json};

/// `IgnorePolicy`: the differences that comparisons leave out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IgnorePolicy {
    #[default]
    Default,
    /// White space at the lines' ends.
    TrimWhitespaces,
    IgnoreWhitespaces,
    /// And empty lines.
    IgnoreWhitespacesChunks,
    /// What a language's own comparison leaves out. No language has one, so this leaves out nothing.
    Formatting,
}

impl IgnorePolicy {
    /// `SmartTextDiffProvider.IGNORE_POLICIES`.
    pub const ALL: [Self; 5] =
        [Self::Default, Self::TrimWhitespaces, Self::IgnoreWhitespaces, Self::IgnoreWhitespacesChunks, Self::Formatting];

    /// The name it is kept by.
    pub fn name(self) -> &'static str {
        match self {
            Self::Default => "DEFAULT",
            Self::TrimWhitespaces => "TRIM_WHITESPACES",
            Self::IgnoreWhitespaces => "IGNORE_WHITESPACES",
            Self::IgnoreWhitespacesChunks => "IGNORE_WHITESPACES_CHUNKS",
            Self::Formatting => "FORMATTING",
        }
    }

    /// Its text's key in DiffBundle.
    pub fn text_key(self) -> &'static str {
        match self {
            Self::Default => "option.ignore.policy.none",
            Self::TrimWhitespaces => "option.ignore.policy.trim",
            Self::IgnoreWhitespaces => "option.ignore.policy.whitespaces",
            Self::IgnoreWhitespacesChunks => "option.ignore.policy.whitespaces.empty.lines",
            Self::Formatting => "option.ignore.policy.formatting",
        }
    }
}

/// `HighlightPolicy`: what is marked within the lines that differ.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HighlightPolicy {
    ByLine,
    #[default]
    ByWord,
    /// And lines that differ next to each other are changes of their own.
    ByWordSplit,
    ByChar,
    /// Nothing is compared.
    DoNotHighlight,
}

impl HighlightPolicy {
    /// `SmartTextDiffProvider.HIGHLIGHT_POLICIES`.
    pub const ALL: [Self; 5] = [Self::ByLine, Self::ByWord, Self::ByWordSplit, Self::ByChar, Self::DoNotHighlight];

    /// The name it is kept by.
    pub fn name(self) -> &'static str {
        match self {
            Self::ByLine => "BY_LINE",
            Self::ByWord => "BY_WORD",
            Self::ByWordSplit => "BY_WORD_SPLIT",
            Self::ByChar => "BY_CHAR",
            Self::DoNotHighlight => "DO_NOT_HIGHLIGHT",
        }
    }

    /// Its text's key in DiffBundle.
    pub fn text_key(self) -> &'static str {
        match self {
            Self::ByLine => "option.highlighting.policy.lines",
            Self::ByWord => "option.highlighting.policy.words",
            Self::ByWordSplit => "option.highlighting.policy.split",
            Self::ByChar => "option.highlighting.policy.symbols",
            Self::DoNotHighlight => "option.highlighting.policy.none",
        }
    }
}

/// `TextDiffSettingsHolder.TextDiffSettings`, for all comparisons together: every place Jolt has them in is `DiffPlaces.DEFAULT`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextDiffSettings {
    /// `isShowWhitespaces`, `isShowLineNumbers`, `isShowGutterIcons` and `isShowIndentLines`.
    pub decorations: Decorations,
    /// `isUseSoftWraps`.
    pub soft_wraps: bool,
    /// `isEnableSyncScroll`: a side scrolls with the other. Not kept for the next run.
    pub sync_scroll: bool,
    /// `isEnableAligningChangesMode`: the same lines are beside each other, with empty rows where a side has fewer.
    pub align_changes: bool,
    pub ignore: IgnorePolicy,
    /// What new comparisons start with: each has its own.
    pub highlight: HighlightPolicy,
    /// `isExpandByDefault`: lines without changes show rather than being folded.
    pub expand_by_default: bool,
    /// `getContextRange`: how many of them stay around changes; none for not folding any.
    pub context_range: Option<usize>,
    pub breadcrumbs: BreadcrumbsPlacement,
}

/// `BreadcrumbsPlacement`: where the sides have their breadcrumbs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BreadcrumbsPlacement {
    Top,
    Bottom,
    #[default]
    Hidden,
}

impl BreadcrumbsPlacement {
    pub const ALL: [Self; 3] = [Self::Top, Self::Bottom, Self::Hidden];

    /// The name it is kept by.
    fn name(self) -> &'static str {
        match self {
            Self::Top => "TOP",
            Self::Bottom => "BOTTOM",
            Self::Hidden => "HIDDEN",
        }
    }

    /// `getActionId`.
    pub fn action(self) -> &'static str {
        match self {
            Self::Top => "EditorBreadcrumbsShowAbove",
            Self::Bottom => "EditorBreadcrumbsShowBelow",
            Self::Hidden => "EditorBreadcrumbsHideBoth",
        }
    }
}

/// `CONTEXT_RANGE_MODES`.
pub const CONTEXT_RANGES: [Option<usize>; 5] = [Some(1), Some(2), Some(4), Some(8), None];

impl Global for TextDiffSettings {}

impl Default for TextDiffSettings {
    fn default() -> Self {
        let decorations = Decorations { whitespaces: false, line_numbers: true, gutter_icons: false, indent_guides: false };
        Self {
            decorations,
            soft_wraps: false,
            sync_scroll: true,
            align_changes: false,
            ignore: Default::default(),
            highlight: Default::default(),
            expand_by_default: true,
            context_range: Some(4),
            breadcrumbs: Default::default(),
        }
    }
}

/// The names the policies are kept by.
const IGNORE: &str = "ignorePolicy";
const HIGHLIGHT: &str = "highlightPolicy";
const BREADCRUMBS: &str = "breadcrumbs";
/// As many lines as in IntelliJ, -1 for none.
const CONTEXT_RANGE: &str = "contextRange";

impl TextDiffSettings {
    pub fn get(cx: &App) -> Self {
        cx.try_global().copied().unwrap_or_default()
    }

    /// The option that a toggle of a comparison's menus switches, by its action.
    pub fn option(&mut self, action: &str) -> Option<&mut bool> {
        if action == "EditorToggleUseSoftWraps" { Some(&mut self.soft_wraps) } else { self.decorations.option(action) }
    }

    /// The options kept, by their names.
    fn kept(&mut self) -> [(&'static str, &mut bool); 7] {
        let Decorations { whitespaces, line_numbers, gutter_icons, indent_guides } = &mut self.decorations;
        [
            ("whitespaces", whitespaces),
            ("lineNumbers", line_numbers),
            ("gutterIcons", gutter_icons),
            ("indentGuides", indent_guides),
            ("softWraps", &mut self.soft_wraps),
            ("expandByDefault", &mut self.expand_by_default),
            ("alignChanges", &mut self.align_changes),
        ]
    }

    pub(crate) fn from_json(saved: &Map<String, Value>) -> Self {
        let mut settings = Self::default();
        for (name, option) in settings.kept() {
            if let Some(value) = saved.get(name).and_then(Value::as_bool) {
                *option = value;
            }
        }
        let named = |name: &str| saved.get(name).and_then(Value::as_str);
        let ignore = named(IGNORE).and_then(|name| IgnorePolicy::ALL.into_iter().find(|policy| policy.name() == name));
        let highlight = named(HIGHLIGHT).and_then(|name| HighlightPolicy::ALL.into_iter().find(|policy| policy.name() == name));
        settings.ignore = ignore.unwrap_or_default();
        settings.highlight = highlight.unwrap_or_default();
        let placement =
            named(BREADCRUMBS).and_then(|name| BreadcrumbsPlacement::ALL.into_iter().find(|placement| placement.name() == name));
        settings.breadcrumbs = placement.unwrap_or_default();
        if let Some(lines) = saved.get(CONTEXT_RANGE).and_then(Value::as_i64) {
            let range = usize::try_from(lines).ok();
            settings.context_range = if CONTEXT_RANGES.contains(&range) { range } else { settings.context_range };
        }
        settings
    }

    /// What differs from the defaults.
    pub(crate) fn to_json(mut self) -> Map<String, Value> {
        let mut defaults = Self::default();
        let options = self.kept().into_iter().zip(defaults.kept());
        let changed = options.filter(|((_, own), (_, default))| own != default);
        let mut saved: Map<_, _> = changed.map(|((name, own), _)| (name.to_owned(), json!(*own))).collect();
        if self.ignore != defaults.ignore {
            saved.insert(IGNORE.to_owned(), json!(self.ignore.name()));
        }
        if self.highlight != defaults.highlight {
            saved.insert(HIGHLIGHT.to_owned(), json!(self.highlight.name()));
        }
        if self.breadcrumbs != defaults.breadcrumbs {
            saved.insert(BREADCRUMBS.to_owned(), json!(self.breadcrumbs.name()));
        }
        if self.context_range != defaults.context_range {
            saved.insert(CONTEXT_RANGE.to_owned(), self.context_range.map_or(json!(-1), |lines| json!(lines)));
        }
        saved
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_was_chosen() {
        let mut settings = TextDiffSettings::default();
        assert!(settings.to_json().is_empty());
        for action in ["EditorToggleShowLineNumbers", "EditorToggleUseSoftWraps"] {
            let option = settings.option(action).unwrap();
            *option = !*option;
        }
        let saved = settings.to_json();
        assert_eq!(Value::Object(saved.clone()), json!({ "lineNumbers": false, "softWraps": true }));
        assert_eq!(TextDiffSettings::from_json(&saved), settings);
        settings.ignore = IgnorePolicy::IgnoreWhitespacesChunks;
        settings.highlight = HighlightPolicy::ByChar;
        let saved = settings.to_json();
        assert_eq!((&saved[IGNORE], &saved[HIGHLIGHT]), (&json!("IGNORE_WHITESPACES_CHUNKS"), &json!("BY_CHAR")));
        assert_eq!(TextDiffSettings::from_json(&saved), settings);
        for range in CONTEXT_RANGES {
            settings.context_range = range;
            assert_eq!(TextDiffSettings::from_json(&settings.to_json()), settings);
        }
        (settings.expand_by_default, settings.align_changes) = (false, true);
        assert_eq!(settings.to_json()["expandByDefault"], json!(false));
        assert!(TextDiffSettings::from_json(&settings.to_json()).align_changes);
        // Scrolling together is on again in the next run.
        settings.sync_scroll = false;
        assert!(TextDiffSettings::from_json(&settings.to_json()).sync_scroll);
        for placement in BreadcrumbsPlacement::ALL {
            settings.breadcrumbs = placement;
            assert_eq!(TextDiffSettings::from_json(&settings.to_json()).breadcrumbs, placement);
        }
    }
}
