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

/// `TextDiffSettingsHolder.TextDiffSettings`: the settings of the comparisons in one place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextDiffSettings {
    pub place: DiffPlace,
    /// `isShowWhitespaces`, `isShowLineNumbers`, `isShowGutterIcons` and `isShowIndentLines`.
    pub decorations: Decorations,
    /// `isUseSoftWraps`.
    pub soft_wraps: bool,
    /// `isEnableSyncScroll`: a side scrolls with the other. Not kept for the next run.
    pub sync_scroll: bool,
    /// `isEnableAligningChangesMode`: the same lines are beside each other, with empty rows where a side has fewer. The same in all
    /// places (`SharedSettings`).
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

impl Default for TextDiffSettings {
    fn default() -> Self {
        let decorations = Decorations { whitespaces: false, line_numbers: true, gutter_icons: false, indent_guides: false };
        Self {
            place: DiffPlace::Default,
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
const ALIGN_CHANGES: &str = "alignChanges";
/// As many lines as in IntelliJ, -1 for none.
const CONTEXT_RANGE: &str = "contextRange";

/// Where a comparison is, whose settings are its own (`DiffPlaces`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DiffPlace {
    /// `DEFAULT`: the editor's tabs and windows.
    #[default]
    Default,
    /// `VCS_LOG_VIEW`: beside the log's changes.
    Log,
    /// `VCS_FILE_HISTORY_VIEW`: in a file's history.
    FileHistory,
}

impl DiffPlace {
    pub const ALL: [Self; 3] = [Self::Default, Self::Log, Self::FileHistory];

    /// The name that its settings are kept by, among those of the first place.
    fn name(self) -> Option<&'static str> {
        match self {
            Self::Default => None,
            Self::Log => Some("VcsLogView"),
            Self::FileHistory => Some("VcsFileHistoryView"),
        }
    }
}

/// The settings of the comparisons in all places, in the order of [`DiffPlace::ALL`] (`TextDiffSettingsHolder.State`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextDiffSettingsHolder([TextDiffSettings; DiffPlace::ALL.len()]);

impl Global for TextDiffSettingsHolder {}

impl Default for TextDiffSettingsHolder {
    fn default() -> Self {
        Self(DiffPlace::ALL.map(TextDiffSettings::at_first))
    }
}

impl TextDiffSettingsHolder {
    pub(crate) fn from_json(saved: &Map<String, Value>) -> Self {
        let own = |place: DiffPlace| place.name().map_or(Some(saved), |name| saved.get(name)?.as_object());
        let align_changes = saved.get(ALIGN_CHANGES).and_then(Value::as_bool).unwrap_or_default();
        Self(DiffPlace::ALL.map(|place| {
            let settings = own(place).map_or_else(|| TextDiffSettings::at_first(place), |saved| TextDiffSettings::from_json(place, saved));
            TextDiffSettings { align_changes, ..settings }
        }))
    }

    /// What differs from the defaults.
    pub(crate) fn to_json(cx: &App) -> Map<String, Value> {
        let mut all = Map::new();
        for settings in cx.try_global::<Self>().copied().unwrap_or_default().0 {
            let mut own = settings.to_json();
            let Some(name) = settings.place.name() else {
                all.extend(own);
                continue;
            };
            own.remove(ALIGN_CHANGES);
            if !own.is_empty() {
                all.insert(name.to_owned(), Value::Object(own));
            }
        }
        all
    }
}

impl TextDiffSettings {
    /// Those of the comparisons in a place.
    pub fn of(place: DiffPlace, cx: &App) -> Self {
        cx.try_global::<TextDiffSettingsHolder>().copied().unwrap_or_default().0[place as usize]
    }

    /// Those of a place before any are chosen (`defaultPlaceSettings`).
    fn at_first(place: DiffPlace) -> Self {
        Self { place, expand_by_default: place == DiffPlace::Default, ..Self::default() }
    }

    /// Gives the comparisons in its place these settings, and all the shared one.
    pub fn set(self, cx: &mut App) {
        let mut all = cx.try_global::<TextDiffSettingsHolder>().copied().unwrap_or_default();
        all.0[self.place as usize] = self;
        for settings in &mut all.0 {
            settings.align_changes = self.align_changes;
        }
        cx.set_global(all);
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
            (ALIGN_CHANGES, &mut self.align_changes),
        ]
    }

    fn from_json(place: DiffPlace, saved: &Map<String, Value>) -> Self {
        let mut settings = Self::at_first(place);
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
    fn to_json(mut self) -> Map<String, Value> {
        let mut defaults = Self::at_first(self.place);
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
        assert_eq!(TextDiffSettings::from_json(DiffPlace::Default, &saved), settings);
        settings.ignore = IgnorePolicy::IgnoreWhitespacesChunks;
        settings.highlight = HighlightPolicy::ByChar;
        let saved = settings.to_json();
        assert_eq!((&saved[IGNORE], &saved[HIGHLIGHT]), (&json!("IGNORE_WHITESPACES_CHUNKS"), &json!("BY_CHAR")));
        assert_eq!(TextDiffSettings::from_json(DiffPlace::Default, &saved), settings);
        for range in CONTEXT_RANGES {
            settings.context_range = range;
            assert_eq!(TextDiffSettings::from_json(DiffPlace::Default, &settings.to_json()), settings);
        }
        (settings.expand_by_default, settings.align_changes) = (false, true);
        assert_eq!(settings.to_json()["expandByDefault"], json!(false));
        assert!(TextDiffSettings::from_json(DiffPlace::Default, &settings.to_json()).align_changes);
        // Scrolling together is on again in the next run.
        settings.sync_scroll = false;
        assert!(TextDiffSettings::from_json(DiffPlace::Default, &settings.to_json()).sync_scroll);
        for placement in BreadcrumbsPlacement::ALL {
            settings.breadcrumbs = placement;
            assert_eq!(TextDiffSettings::from_json(DiffPlace::Default, &settings.to_json()).breadcrumbs, placement);
        }
    }

    #[test]
    fn places_have_their_own() {
        let mut all = TextDiffSettingsHolder::default();
        assert_eq!(all.0.map(|settings| settings.expand_by_default), [true, false, false]);
        all.0[DiffPlace::Log as usize].soft_wraps = true;
        all.0[DiffPlace::FileHistory as usize].expand_by_default = true;
        for settings in &mut all.0 {
            settings.align_changes = true;
        }
        let saved = json!({ "alignChanges": true, "VcsLogView": { "softWraps": true }, "VcsFileHistoryView": { "expandByDefault": true } });
        assert_eq!(TextDiffSettingsHolder::from_json(saved.as_object().unwrap()), all);
    }
}
