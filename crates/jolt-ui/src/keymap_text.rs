// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/openapi/keymap/KeymapTextContext.java
// - platform/platform-api/src/com/intellij/openapi/keymap/MacKeymapUtil.java
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/ui/ShortcutTextUi.kt

//! How shortcuts are written (`KeymapUtil`): with the keys' symbols on macOS, and as
//! "Ctrl+Shift+A" on the other systems.

use gpui::SharedString;

/// A key with whether Control, Alt (Option), Shift and Meta (Command) are held, by gpui's name.
pub type Stroke<'a> = (bool, bool, bool, bool, &'a str);

const MAC: bool = cfg!(target_os = "macos");

/// `KeymapUtil.getShortcutText`: a second stroke comes after a comma.
pub fn shortcut_text(strokes: &[Stroke]) -> String {
    text(strokes, MAC)
}

/// A shortcut's keys apart (`ShortcutTextList.getShortcutTexts`): each modifier, then the key, of
/// each stroke.
pub fn shortcut_keys(strokes: &[Stroke]) -> Vec<SharedString> {
    keys(strokes, MAC)
}

/// `getModifiersText` before a key or a click: "⌥⇧", or "Alt+Shift+".
pub fn modifiers_text(ctrl: bool, alt: bool, shift: bool, meta: bool) -> String {
    prefix((ctrl, alt, shift, meta), MAC)
}

/// `getModifierDoubleClickText` for Shift pressed twice, as Search Everywhere's shortcut is.
pub fn double_shift_text() -> &'static str {
    if MAC { "\u{21E7} \u{21E7}" } else { "Shift Shift" }
}

fn text(strokes: &[Stroke], mac: bool) -> String {
    let stroke = |&(ctrl, alt, shift, meta, key): &Stroke| prefix((ctrl, alt, shift, meta), mac) + &key_text(key, mac);
    strokes.iter().map(stroke).collect::<Vec<_>>().join(", ")
}

fn keys(strokes: &[Stroke], mac: bool) -> Vec<SharedString> {
    let mut keys = Vec::new();
    for &(ctrl, alt, shift, meta, key) in strokes {
        keys.extend(modifiers((ctrl, alt, shift, meta), mac).map(SharedString::from));
        keys.push(key_text(key, mac).into());
    }
    keys
}

fn prefix(held: (bool, bool, bool, bool), mac: bool) -> String {
    modifiers(held, mac).map(|modifier| if mac { modifier.to_owned() } else { format!("{modifier}+") }).collect()
}

/// `MacKeymapUtil.getModifiersText`, or `KeyEvent.getKeyModifiersText`, each in its order.
fn modifiers((ctrl, alt, shift, meta): (bool, bool, bool, bool), mac: bool) -> impl Iterator<Item = &'static str> {
    let names = if mac {
        [(ctrl, "\u{2303}"), (alt, "\u{2325}"), (shift, "\u{21E7}"), (meta, "\u{2318}")]
    } else {
        [(meta, "Meta"), (ctrl, "Ctrl"), (alt, "Alt"), (shift, "Shift")]
    };
    names.into_iter().filter(|(held, _)| *held).map(|(_, name)| name)
}

fn key_text(key: &str, mac: bool) -> String {
    if mac { mac_key_text(key) } else { java_key_text(key) }
}

/// `MacKeymapUtil.getKeyText` for gpui's key names.
fn mac_key_text(key: &str) -> String {
    match key {
        "backspace" => "\u{232B}".into(),
        "escape" => "\u{238B}".into(),
        "tab" => "\u{21E5}".into(),
        "space" => "Space".into(),
        "delete" => "\u{2326}".into(),
        "home" => "\u{2196}".into(),
        "end" => "\u{2198}".into(),
        "pageup" => "\u{21DE}".into(),
        "pagedown" => "\u{21DF}".into(),
        "up" => "\u{2191}".into(),
        "down" => "\u{2193}".into(),
        "left" => "\u{2190}".into(),
        "right" => "\u{2192}".into(),
        "enter" => "\u{23CE}".into(),
        "insert" => "Insert".into(),
        // The keypad's plus and minus read as the main keys'; its other keys get the keypad sign.
        "numpad_add" => "+".into(),
        "numpad_subtract" => "-".into(),
        "numpad_multiply" => "\u{2328} *".into(),
        "numpad_divide" => "\u{2328}/".into(),
        key if key.starts_with("numpad") => format!("\u{2328}{}", &key["numpad".len()..]),
        key => key.to_uppercase(),
    }
}

/// `KeymapTextContext.getKeyText` for gpui's key names: signs of its own for some keys, else
/// `KeyEvent.getKeyText`, which names them in words.
fn java_key_text(key: &str) -> String {
    match key {
        "backspace" => "Backspace".into(),
        "escape" => "Escape".into(),
        "tab" => "Tab".into(),
        "space" => "Space".into(),
        "delete" => "Delete".into(),
        "home" => "Home".into(),
        "end" => "End".into(),
        "pageup" => "Page Up".into(),
        "pagedown" => "Page Down".into(),
        "up" => "Up".into(),
        "down" => "Down".into(),
        "left" => "Left".into(),
        "right" => "Right".into(),
        "enter" => "Enter".into(),
        "insert" => "Insert".into(),
        "," => "Comma".into(),
        "-" => "Minus".into(),
        "'" => "Quote".into(),
        "numpad_add" => "NumPad +".into(),
        "numpad_subtract" => "NumPad -".into(),
        "numpad_multiply" => "NumPad *".into(),
        "numpad_divide" => "NumPad /".into(),
        key if key.starts_with("numpad") => format!("NumPad-{}", &key["numpad".len()..]),
        key => key.to_uppercase(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_read_as_on_macos() {
        let text = |strokes: &[Stroke]| text(strokes, true);
        assert_eq!(text(&[(false, true, false, false, "f3")]), "\u{2325}F3");
        assert_eq!(text(&[(false, false, true, true, "o")]), "\u{21E7}\u{2318}O");
        assert_eq!(text(&[(false, false, false, false, "f3")]), "F3");
        assert_eq!(keys(&[(true, false, true, false, "a")], true), ["\u{2303}", "\u{21E7}", "A"]);
    }

    /// The texts of IntelliJ's main menu on Windows.
    #[test]
    fn shortcuts_read_as_on_windows() {
        let text = |strokes: &[Stroke]| text(strokes, false);
        assert_eq!(text(&[(true, true, true, false, "insert")]), "Ctrl+Alt+Shift+Insert");
        assert_eq!(text(&[(true, true, false, false, "s")]), "Ctrl+Alt+S");
        assert_eq!(text(&[(true, false, false, false, "numpad_subtract")]), "Ctrl+NumPad -");
        assert_eq!(text(&[(true, false, false, false, "k"), (true, false, false, false, "c")]), "Ctrl+K, Ctrl+C");
        assert_eq!(keys(&[(true, false, true, false, "pageup")], false), ["Ctrl", "Shift", "Page Up"]);
        assert_eq!(prefix((false, true, true, false), false), "Alt+Shift+");
    }
}
