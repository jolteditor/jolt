// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/ide/actions/QuickChangeColorSchemeAction.java.

//! The question whether to change the theme too, after an editor color scheme was chosen that is dark where the theme is light, or
//! the other way around.

use gpui::{App, SharedString};
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::{ActiveTheme as _, SchemesOfThemes, Theme};

const APPLICATION: &str = "messages.ApplicationBundle";

/// `changeLafIfNecessary`, once the editors use the scheme `new` in place of `old`.
pub fn change_theme_if_necessary(old: &str, new: &str, cx: &mut App) {
    // Before the theme can change: the scheme it was used with stays its own.
    SchemesOfThemes::remember(old, cx);
    let theme = cx.theme();
    let dark = jolt_ui::color_util::is_dark(jolt_ui::hsla(theme.editor_scheme().default_background()));
    if dark == theme.is_dark() {
        SchemesOfThemes::remember(new, cx);
        return;
    }
    let brightness = if dark { "dark" } else { "bright" };
    let text = |key: &str, values: &[&str]| -> SharedString { crate::text::text(APPLICATION, key, values, cx) };
    let options = AlertOptions {
        title: text("color.scheme.theme.change.confirmation.title", &["Jolt"]),
        message: text("color.scheme.theme.change.confirmation", &[brightness, "Jolt"]),
        options: vec!["&Yes".into(), "&No".into()],
        default: 0,
        icon: AlertIcon::Question,
        do_not_ask: None,
        help: None,
    };
    let name = new.to_owned();
    let on_close = move |choice, cx: &mut App| {
        if choice == Some(0) {
            // The first theme it comes with, else the usual one.
            let os = jolt_theme::Os::current();
            let id = jolt_theme::shown_themes(os)
                .into_iter()
                .find(|theme| jolt_theme::load_theme(theme.id, os).is_ok_and(|theme| theme.editor_scheme() == Some(name.as_str())))
                .map_or(jolt_theme::default_theme_id(dark), |theme| theme.id);
            if let Err(error) = Theme::set_keeping_scheme(id, cx) {
                log::error!("cannot load theme {id:?}: {error}");
            }
        } else {
            SchemesOfThemes::remember(&name, cx);
        }
        crate::save(cx);
        cx.refresh_windows();
    };
    // The window that asks is still handling a click, and closes with it on OK (`invokeLater`).
    cx.spawn(async move |cx| {
        cx.update(|cx| {
            let front = cx.active_window().into_iter().chain(cx.window_stack().unwrap_or_default());
            let Some(open) = front.into_iter().find(|front| front.update(cx, |_, _, _| ()).is_ok()) else { return };
            open.update(cx, |_, window, cx| AlertDialog::show(options, window, on_close, cx)).ok();
        });
    })
    .detach();
}
