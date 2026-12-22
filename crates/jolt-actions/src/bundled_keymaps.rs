// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/openapi/keymap/impl/DefaultKeymap.kt.

//! The bundled keymaps: which are offered on this system, which is the default, and their names.

use crate::{DEFAULT_KEYMAP, MAC_KEYMAP};

const GNOME: &str = "Default for GNOME";
const KDE: &str = "Default for KDE";
const X_WINDOW: &str = "Default for XWin";
const MAC_CLASSIC: &str = "Mac OS X";

/// The keymaps for macOS alone (`isKnownMacOSKeymap`).
const MAC_ONLY: [&str; 6] =
    [MAC_CLASSIC, MAC_KEYMAP, "macOS System Shortcuts", "Eclipse (Mac OS X)", "Sublime Text (Mac OS X)", "Visual Studio OSX"];

/// Whether a bundled keymap is offered on this system: not those of other systems
/// (`isBundledKeymapHidden`), nor on macOS the default one (`KeymapSchemeManager.FILTER`).
pub(crate) fn is_offered(name: &str) -> bool {
    let mac = cfg!(target_os = "macos");
    let linux_only = [X_WINDOW, GNOME, KDE].contains(&name);
    !(linux_only && (mac || cfg!(windows)) || mac && name == DEFAULT_KEYMAP || !mac && MAC_ONLY.contains(&name))
}

/// `DefaultKeymap.defaultKeymapName`.
pub fn default_keymap_name() -> &'static str {
    if cfg!(target_os = "macos") {
        return MAC_KEYMAP;
    }
    if cfg!(windows) {
        return DEFAULT_KEYMAP;
    }
    // `UnixDesktopEnv`.
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_lowercase();
    if desktop.contains("gnome") {
        GNOME
    } else if desktop.contains("kde") {
        KDE
    } else {
        X_WINDOW
    }
}

/// `getKeymapPresentableName`; the keymap named after IntelliJ is "Classic" here.
pub fn keymap_presentable_name(name: &str) -> String {
    match name {
        MAC_KEYMAP => "macOS".to_owned(),
        DEFAULT_KEYMAP => "Windows".to_owned(),
        GNOME => "GNOME".to_owned(),
        KDE => "KDE".to_owned(),
        X_WINDOW => "XWin".to_owned(),
        MAC_CLASSIC if cfg!(target_os = "macos") => "Classic".to_owned(),
        MAC_CLASSIC => "Classic (macOS)".to_owned(),
        "NetBeans 6.5" => "NetBeans".to_owned(),
        _ => match name.strip_suffix(" (Mac OS X)").or_else(|| name.strip_suffix(" OSX")) {
            Some(name) => format!("{name} (macOS)"),
            None => name.to_owned(),
        },
    }
}

/// The key of a bundled keymap's description in `KeyMapBundle` (`getKeymapDescription`).
pub fn keymap_description_key(name: &str) -> String {
    format!("keymap.{}.description", name.replace(' ', "_"))
}
