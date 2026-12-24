// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/ide/ui/laf/LafManagerImpl.kt (autodetect,
// syncTheme, syncEditorScheme).

//! Sync with OS (`LafManager.autodetect`): the theme follows the system's light or dark
//! appearance, with the preferred theme for each.

use std::time::Duration;

use gpui::{App, Global, WindowAppearance};
use jolt_ui::{ActiveTheme, SchemesOfThemes, Theme};

#[derive(Clone, Debug, PartialEq)]
pub struct ThemeSync {
    pub enabled: bool,
    pub preferred_dark: String,
    pub preferred_light: String,
    /// `preferredDarkEditorSchemeId`, `preferredLightEditorSchemeId`: none for the one used with the theme.
    pub preferred_dark_scheme: Option<String>,
    pub preferred_light_scheme: Option<String>,
}

impl Default for ThemeSync {
    fn default() -> Self {
        Self {
            enabled: false,
            preferred_dark: jolt_theme::default_theme_id(true).into(),
            preferred_light: jolt_theme::default_theme_id(false).into(),
            preferred_dark_scheme: None,
            preferred_light_scheme: None,
        }
    }
}

impl Global for ThemeSync {}

impl ThemeSync {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().cloned().unwrap_or_default()
    }

    /// `preferredOrDefaultLaf`.
    pub fn theme(&self, dark: bool) -> &str {
        if dark { &self.preferred_dark } else { &self.preferred_light }
    }

    /// The editor scheme chosen for the light or the dark theme, or the one used with it
    /// (`associatedToPreferredLafOrDefaultEditorColorSchemeName`).
    pub fn scheme(&self, dark: bool, cx: &App) -> String {
        let chosen = if dark { &self.preferred_dark_scheme } else { &self.preferred_light_scheme };
        let known = |name: &String| jolt_theme::EDITOR_SCHEMES.iter().any(|(scheme, _)| scheme == name);
        chosen.clone().filter(known).or_else(|| SchemesOfThemes::of(self.theme(dark), cx)).unwrap_or_else(|| {
            let theme = jolt_theme::load_theme(self.theme(dark), jolt_theme::Os::current());
            theme.map_or_else(|_| if dark { "Darcula" } else { "Default" }.to_owned(), |theme| theme.editor_scheme_or_default().to_owned())
        })
    }

    /// Turns syncing on or off (`setAutodetect`): the scheme in use stays the theme's.
    pub fn set_enabled(enabled: bool, cx: &mut App) {
        let mut settings = Self::get(cx);
        if settings.enabled == enabled {
            return;
        }
        if enabled {
            let scheme = cx.theme().editor_scheme().name.clone();
            SchemesOfThemes::remember(&scheme, cx);
        }
        settings.enabled = enabled;
        cx.set_global(settings);
        sync(cx);
    }
}

/// `syncThemeAndEditorScheme`: switches to the preferred theme of the system's appearance and its scheme when syncing.
pub fn sync(cx: &mut App) {
    let settings = ThemeSync::get(cx);
    if !settings.enabled {
        return;
    }
    let dark = matches!(cx.window_appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark);
    let expected = settings.theme(dark);
    if cx.theme().id() != expected
        && let Err(error) = Theme::set_keeping_scheme(expected, cx)
    {
        log::error!("cannot load theme {expected:?}: {error}");
    }
    let scheme = settings.scheme(dark, cx);
    Theme::set_editor_scheme(&scheme, cx);
}

/// Checks the system's appearance every second, as it can change at any time.
pub fn watch(cx: &mut App) {
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            cx.update(sync);
        }
    })
    .detach();
}
