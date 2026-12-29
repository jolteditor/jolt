//! The pages' texts, from IntelliJ's message bundles.

use gpui::{App, Global, SharedString};
use jolt_actions::Bundles;
use jolt_ui::popup_menu::ActionTexts;

struct Messages(Bundles);

impl Global for Messages {}

/// The text for `key` in `bundle` (`messages.IdeBundle`), without its mnemonic marker; the key
/// itself when it is missing.
pub fn message(bundle: &str, key: &str, cx: &mut App) -> SharedString {
    if cx.try_global::<Messages>().is_none() {
        cx.set_global(Messages(crate::registry::bundles()));
    }
    match cx.global::<Messages>().0.get(bundle, key) {
        Some(text) => crate::registry::without_mnemonic(text).into(),
        None => {
            log::warn!("no {key} in {bundle}");
            SharedString::from(key.to_owned())
        }
    }
}

/// `messageOrNull`: the text for `key`, if there is one.
pub fn optional_message(bundle: &str, key: &str, cx: &App) -> Option<SharedString> {
    ActionTexts::message(bundle, key, &[], cx)
}

/// The text of a control, with its mnemonic marked (`jolt_ui::mnemonic::MNEMONIC`).
pub fn control_text(bundle: &str, key: &str, cx: &App) -> SharedString {
    jolt_ui::mnemonic::replace_mnemonic_ampersand(&text(bundle, key, &[], cx)).into()
}

pub fn text(bundle: &str, key: &str, args: &[&str], cx: &App) -> SharedString {
    ActionTexts::message(bundle, key, args, cx).unwrap_or_default()
}

/// `RevealFileAction.getFileManagerName`.
pub fn file_manager_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "Finder"
    } else if cfg!(target_os = "windows") {
        "Explorer"
    } else {
        "File Manager"
    }
}
