// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/ui/laf/UiThemeProviderListManager.kt
// - platform/platform-impl/src/com/intellij/ide/ui/laf/ThemeListProviderImpl.kt
// - platform/platform-impl/src/com/intellij/ide/ui/laf/LegacyThemes.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/colors/impl/EditorColorSchemesSorterImpl.kt
// - platform/platform-impl/resources/intellij.platform.ide.impl.xml (the theme providers)

use crate::bean::{ThemeBean, import_from_parent_theme, read_theme};
use crate::{Os, ThemeError, UiTheme};

/// The UI a theme is for (`themeProvider`'s `targetUi`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetUi {
    Classic,
    New,
    Islands,
    Unspecified,
}

/// A theme shipped inside the binary.
#[derive(Clone, Copy, Debug)]
pub struct BundledTheme {
    pub id: &'static str,
    pub json: &'static str,
    pub target_ui: TargetUi,
}

pub const DARCULA_ID: &str = "Darcula";
pub const INTELLIJ_ID: &str = "IntelliJ";
pub const EXPERIMENTAL_DARK_ID: &str = "ExperimentalDark";
pub const EXPERIMENTAL_LIGHT_ID: &str = "ExperimentalLight";
pub const EXPERIMENTAL_LIGHT_WITH_LIGHT_HEADER_ID: &str = "ExperimentalLightWithLightHeader";
pub const ISLANDS_DARK_ID: &str = "Islands Dark";
pub const ISLANDS_LIGHT_ID: &str = "Islands Light";
/// `UITheme.ISLANDS_DARCULA_ID`.
pub const ISLANDS_DARCULA_ID: &str = "Islands Darcula";
pub const HIGH_CONTRAST_ID: &str = "JetBrainsHighContrastTheme";

/// The parent of a dark theme that names none.
pub const DEFAULT_DARK_PARENT_THEME: &str = DARCULA_ID;
/// The parent of a light theme that names none.
pub const DEFAULT_LIGHT_PARENT_THEME: &str = INTELLIJ_ID;

/// The theme a new installation starts with (`DefaultNewUiThemeStrategy`).
pub fn default_theme_id(dark: bool) -> &'static str {
    if dark { ISLANDS_DARK_ID } else { ISLANDS_LIGHT_ID }
}

pub const BUNDLED_THEMES: &[BundledTheme] = &[
    BundledTheme { id: DARCULA_ID, json: include_str!("../themes/darcula.theme.json"), target_ui: TargetUi::Classic },
    BundledTheme { id: INTELLIJ_ID, json: include_str!("../themes/intellijlaf.theme.json"), target_ui: TargetUi::Classic },
    BundledTheme { id: EXPERIMENTAL_LIGHT_ID, json: include_str!("../themes/expUI_light.theme.json"), target_ui: TargetUi::New },
    BundledTheme {
        id: EXPERIMENTAL_LIGHT_WITH_LIGHT_HEADER_ID,
        json: include_str!("../themes/expUI_light_with_light_header.theme.json"),
        target_ui: TargetUi::New,
    },
    BundledTheme { id: EXPERIMENTAL_DARK_ID, json: include_str!("../themes/expUI_dark.theme.json"), target_ui: TargetUi::New },
    BundledTheme { id: HIGH_CONTRAST_ID, json: include_str!("../themes/HighContrast.theme.json"), target_ui: TargetUi::Unspecified },
    BundledTheme { id: ISLANDS_DARK_ID, json: include_str!("../themes/ManyIslandsDark.theme.json"), target_ui: TargetUi::Islands },
    BundledTheme { id: ISLANDS_LIGHT_ID, json: include_str!("../themes/ManyIslandsLight.theme.json"), target_ui: TargetUi::Islands },
    BundledTheme { id: ISLANDS_DARCULA_ID, json: include_str!("../themes/ManyIslandsDarcula.theme.json"), target_ui: TargetUi::Islands },
];

/// A theme the theme lists show: its id, its name and whether it is dark.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShownTheme {
    pub id: &'static str,
    pub name: String,
    pub dark: bool,
}

/// The themes the theme lists show, in groups (`ThemeListProviderImpl.getShownThemes` in the New
/// UI, with no themes from plugins): the Islands themes with High Contrast, then the New UI's with
/// Darcula. `ide.show.legacy.themes` is on by default, so the legacy themes show.
pub fn shown_themes(os: Os) -> Vec<Vec<ShownTheme>> {
    let shown = |theme: &BundledTheme| {
        let bean = read_theme(theme.json, os).ok();
        let dark = bean.as_ref().is_some_and(|bean| bean.dark);
        ShownTheme { id: theme.id, name: bean.and_then(|bean| bean.name).unwrap_or_else(|| theme.id.to_owned()), dark }
    };
    let of = |target: TargetUi| BUNDLED_THEMES.iter().filter(move |theme| theme.target_ui == target);
    let mut new_ui: Vec<ShownTheme> = of(TargetUi::New).map(shown).collect();
    // IntelliJ Light is for the Classic UI only, and High Contrast joins the Islands themes.
    let mut classic: Vec<ShownTheme> = of(TargetUi::Classic)
        .chain(of(TargetUi::Unspecified))
        .filter(|theme| ![HIGH_CONTRAST_ID, INTELLIJ_ID, "JetBrainsLightTheme"].contains(&theme.id))
        .map(shown)
        .collect();
    let mut islands: Vec<ShownTheme> = of(TargetUi::Islands).map(shown).collect();
    for list in [&mut new_ui, &mut classic, &mut islands] {
        list.sort_by(|a, b| a.name.cmp(&b.name));
    }
    if let Some(high_contrast) = find_bundled_theme(HIGH_CONTRAST_ID) {
        islands.push(shown(high_contrast));
    }
    if !islands.is_empty() {
        if let Some(index) = islands.iter().position(|theme| theme.id == ISLANDS_DARCULA_ID) {
            let darcula = islands.remove(index);
            islands.insert(2.min(islands.len()), darcula);
        }
        if let Some(theme) = find_bundled_theme(DARCULA_ID) {
            new_ui.push(shown(theme));
            classic.retain(|theme| theme.id != DARCULA_ID);
        }
    }
    [islands, new_ui, classic].into_iter().filter(|group| !group.is_empty()).collect()
}

/// An editor color scheme the lists show: its name and how it shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShownScheme {
    pub name: String,
    pub shown: String,
}

/// Some schemes of a list, with a line above unless they are the first ones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SchemeGroup {
    /// Whether they are the user's own, which have a title (`combobox.list.custom.section.title`).
    pub custom: bool,
    pub schemes: Vec<ShownScheme>,
}

/// The editor color schemes the lists show, in groups (`EditorColorSchemesSorterImpl.getOrderedSchemes` in the New UI): those of
/// the first group of themes in its order, then the other bundled ones by the name shown, then the user's own `custom` by name.
pub fn shown_editor_schemes(custom: &crate::UserSchemes, os: Os) -> Vec<SchemeGroup> {
    const DARCULA_FAMILY: [&str; 2] = ["Darcula", "Darcula Contrast"];
    let mut others = crate::EDITOR_SCHEMES.to_vec();
    let mut first = Vec::new();
    let mut take = |name: &str| {
        if let Some(index) = others.iter().position(|(other, _)| *other == name) {
            first.push(others.remove(index));
        }
    };
    for theme in shown_themes(os).into_iter().next().unwrap_or_default() {
        let Ok(theme) = load_theme(theme.id, os) else { continue };
        let name = theme.editor_scheme_or_default();
        if DARCULA_FAMILY.contains(&name) {
            DARCULA_FAMILY.into_iter().for_each(&mut take);
        } else {
            take(name);
        }
    }
    others.sort_by_key(|(_, shown)| *shown);
    let bundled = |group: Vec<(&str, &str)>| {
        let schemes = group.into_iter().map(|(name, shown)| ShownScheme { name: name.to_owned(), shown: shown.to_owned() });
        SchemeGroup { custom: false, schemes: schemes.collect() }
    };
    let mut own: Vec<_> = custom.own().map(|scheme| ShownScheme { name: scheme.name.clone(), shown: scheme.name.clone() }).collect();
    // `EditorColorSchemesComparator`.
    own.sort_by_key(|scheme| scheme.name.to_lowercase());
    let groups = [bundled(first), bundled(others), SchemeGroup { custom: true, schemes: own }];
    groups.into_iter().filter(|group| !group.schemes.is_empty()).collect()
}

pub fn find_bundled_theme(id: &str) -> Option<&'static BundledTheme> {
    BUNDLED_THEMES.iter().find(|theme| theme.id == id)
}

/// Loads a bundled theme with its whole parent chain.
pub fn load_theme(id: &str, os: Os) -> Result<UiTheme, ThemeError> {
    let bean = load_bean(id, os, 0)?;
    Ok(UiTheme::new(id, bean, None))
}

/// Reads a theme and merges in its parents, nearest first.
fn load_bean(id: &str, os: Os, depth: usize) -> Result<ThemeBean, ThemeError> {
    if depth > BUNDLED_THEMES.len() {
        return Err(ThemeError::ParentCycle(id.to_owned()));
    }
    let theme = find_bundled_theme(id).ok_or_else(|| ThemeError::NotFound(id.to_owned()))?;
    let mut bean = read_theme(theme.json, os)?;

    let default_parent = if bean.dark { DEFAULT_DARK_PARENT_THEME } else { DEFAULT_LIGHT_PARENT_THEME };
    let parent_id = match bean.parent_theme.clone() {
        Some(parent) => Some(parent),
        None if id != DARCULA_ID && id != default_parent => Some(default_parent.to_owned()),
        None => None,
    };
    if let Some(parent_id) = parent_id {
        let parent = load_bean(&parent_id, os, depth + 1)?;
        import_from_parent_theme(&mut bean, &parent);
    }
    Ok(bean)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Insets, UiDefaults};

    #[test]
    fn every_bundled_theme_loads() {
        for theme in BUNDLED_THEMES {
            let loaded = load_theme(theme.id, Os::Mac).unwrap();
            let defaults = UiDefaults::from_theme(&loaded, false, false);
            assert!(defaults.len() > 500, "{} has only {} keys", theme.id, defaults.len());
        }
    }

    #[test]
    fn islands_dark_resolves_through_its_parents() {
        let theme = load_theme(ISLANDS_DARK_ID, Os::Mac).unwrap();
        assert!(theme.is_dark());
        assert_eq!(theme.name(), "Islands Dark");
        let defaults = UiDefaults::from_theme(&theme, false, false);

        // Defined by Islands Dark itself.
        assert_eq!(defaults.int("Island.arc"), Some(20));
        assert_eq!(defaults.insets("EditorTabs.tabInsets"), Some(Insets::new(-6, 8, -6, 8)));
        // Named colors resolve to real colors.
        let main = defaults.color("MainWindow.background").unwrap();
        let tool_window = defaults.color("ToolWindow.background").unwrap();
        assert_eq!(main.a, 0xFF);
        assert_ne!(main, tool_window);
        // Keys inherited from the New UI Dark parent are present.
        assert!(defaults.color("Tree.background").is_some());
        assert!(!theme.icon_color_palette().is_empty());
    }

    #[test]
    fn theme_list_groups_as_intellij_does() {
        let groups = shown_themes(Os::Mac);
        let names: Vec<Vec<&str>> = groups.iter().map(|group| group.iter().map(|theme| theme.name.as_str()).collect()).collect();
        assert_eq!(
            names,
            [
                vec!["Islands Dark", "Islands Light", "Islands Darcula", "High Contrast"],
                vec!["Dark", "Light", "Light with Light Header", "Darcula"],
            ]
        );
    }

    #[test]
    fn editor_schemes_are_listed_as_the_themes_are() {
        let names = |custom: &crate::UserSchemes| -> Vec<Vec<String>> {
            let groups = shown_editor_schemes(custom, Os::Mac).into_iter();
            groups.map(|group| group.schemes.into_iter().map(|scheme| scheme.shown).collect()).collect()
        };
        let bundled = [vec!["Islands Dark", "Light", "Darcula", "Darcula Contrast", "High contrast"], vec!["Classic Light", "Dark"]];
        let mut custom = crate::UserSchemes::default();
        assert_eq!(names(&custom), bundled);
        let dark = crate::load_editor_scheme("Dark", Os::Mac).unwrap();
        custom.put(dark.copy_as("one"));
        custom.put(dark.copy_as("Two"));
        custom.put(dark.copy_as("One more"));
        // A changed copy of a bundled scheme takes its place.
        custom.put(std::sync::Arc::new(dark).editable());
        assert_eq!(names(&custom), [&bundled[..], &[vec!["one", "One more", "Two"]]].concat());
    }

    #[test]
    fn compact_mode_uses_compact_values() {
        let theme = load_theme(ISLANDS_DARK_ID, Os::Mac).unwrap();
        let defaults = UiDefaults::from_theme(&theme, true, false);
        assert_eq!(defaults.int("Island.arc"), Some(16));
    }

    #[test]
    fn a_different_tool_window_background_uses_the_alternative_values() {
        let theme = load_theme(ISLANDS_DARK_ID, Os::Mac).unwrap();
        let (usual, alternative) = (UiDefaults::from_theme(&theme, false, false), UiDefaults::from_theme(&theme, false, true));
        assert_ne!(usual.color("ToolWindow.background"), alternative.color("ToolWindow.background"));
        assert_eq!(alternative.color("ToolWindow.background"), usual.color("alt.ToolWindow.background"));
        assert_eq!(alternative.color("EditorTabs.background"), usual.color("EditorTabs.background"));
    }

    #[test]
    fn islands_light_is_light() {
        let theme = load_theme(ISLANDS_LIGHT_ID, Os::Mac).unwrap();
        assert!(!theme.is_dark());
        let defaults = UiDefaults::from_theme(&theme, false, false);
        let background = defaults.color("MainWindow.background").unwrap();
        assert!(background.r > 0x80, "{background:?} should be light");
        assert_eq!(background.a, 0xFF);
    }
}
