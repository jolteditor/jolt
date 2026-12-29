// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/openapi/keymap/KeymapTextContext.java
// - platform/platform-api/src/com/intellij/openapi/keymap/MacKeymapUtil.java
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/ui/ShortcutTextUi.kt
// - platform/platform-api/src/com/intellij/ide/ui/text/ShortcutsRenderingUtil.kt

//! How shortcuts are written (`KeymapUtil`): with the keys' symbols on macOS, and as
//! "Ctrl+Shift+A" on the other systems.

use gpui::SharedString;

use crate::advanced_settings::SHORTCUTS_IN_WORDS;

/// A key with whether Control, Alt (Option), Shift and Meta (Command) are held, by gpui's name.
pub type Stroke<'a> = (bool, bool, bool, bool, &'a str);

const MAC: bool = cfg!(target_os = "macos");

/// How shortcuts are written.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Writing {
    /// macOS's symbols.
    Symbols,
    /// macOS's keys by their names (`isSimplifiedMacShortcuts`).
    Words,
    /// As on the other systems.
    Java,
}

impl Writing {
    fn here() -> Self {
        match (MAC, SHORTCUTS_IN_WORDS.is_on()) {
            (true, false) => Self::Symbols,
            (true, true) => Self::Words,
            (false, _) => Self::Java,
        }
    }

    fn on(mac: bool) -> Self {
        if mac { Self::Symbols } else { Self::Java }
    }
}

/// `KeymapUtil.getShortcutText`: a second stroke comes after a comma.
pub fn shortcut_text(strokes: &[Stroke]) -> String {
    text(strokes, Writing::here())
}

/// A shortcut as one of the systems writes it, whatever this one is (the Presentation Assistant's `getShortcutText`).
pub fn shortcut_text_on(strokes: &[Stroke], mac: bool) -> String {
    text_on(strokes, mac, MAC)
}

/// A shortcut's keys apart (`ShortcutTextList.getShortcutTexts`): each modifier, then the key, of
/// each stroke.
pub fn shortcut_keys(strokes: &[Stroke]) -> Vec<SharedString> {
    keys(strokes, Writing::here())
}

/// A shortcut's keys apart, as a text draws them (`ShortcutsRenderingUtil.getKeyboardShortcutData`): some with their names, and a comma
/// before a second stroke.
pub fn text_keys(strokes: &[Stroke]) -> Vec<SharedString> {
    named_keys(strokes, Writing::here())
}

/// `getModifiersText` before a key or a click: "⌥⇧", or "Alt+Shift+".
pub fn modifiers_text(ctrl: bool, alt: bool, shift: bool, meta: bool) -> String {
    prefix((ctrl, alt, shift, meta), Writing::here())
}

/// `getModifierDoubleClickText` for Shift pressed twice, as Search Everywhere's shortcut is.
pub fn double_shift_text() -> &'static str {
    if Writing::here() == Writing::Symbols { "\u{21E7} \u{21E7}" } else { "Shift Shift" }
}

fn text(strokes: &[Stroke], writing: Writing) -> String {
    let stroke = |&(ctrl, alt, shift, meta, key): &Stroke| prefix((ctrl, alt, shift, meta), writing) + &key_text(key, writing);
    strokes.iter().map(stroke).collect::<Vec<_>>().join(", ")
}

/// `getKeystrokeText`: `here` is whether macOS writes it, where Java has signs for the keys in the others' texts too.
fn text_on(strokes: &[Stroke], mac: bool, here: bool) -> String {
    if mac || !here {
        return text(strokes, Writing::on(mac));
    }
    let stroke = |&(ctrl, alt, shift, meta, key): &Stroke| prefix((ctrl, alt, shift, meta), Writing::Java) + &awt_mac_key_text(key);
    strokes.iter().map(stroke).collect::<Vec<_>>().join(", ")
}

fn keys(strokes: &[Stroke], writing: Writing) -> Vec<SharedString> {
    let mut keys = Vec::new();
    for &(ctrl, alt, shift, meta, key) in strokes {
        keys.extend(modifiers((ctrl, alt, shift, meta), writing).map(SharedString::from));
        keys.push(key_text(key, writing).into());
    }
    keys
}

fn named_keys(strokes: &[Stroke], writing: Writing) -> Vec<SharedString> {
    let mut keys: Vec<SharedString> = Vec::new();
    for &(ctrl, alt, shift, meta, key) in strokes {
        if !keys.is_empty() {
            keys.push(",".into());
        }
        if writing == Writing::Words {
            // `getSimplifiedMacModifier`, in the order of `MacKeymapUtil.getModifiersText`.
            let names = [(ctrl, "\u{2303} Ctrl"), (alt, "\u{2325} Opt"), (shift, "\u{21E7} Shift"), (meta, "\u{2318} Cmd")];
            keys.extend(names.into_iter().filter(|(held, _)| *held).map(|(_, name)| unbroken(name)));
        } else {
            keys.extend(modifiers((ctrl, alt, shift, meta), writing).map(SharedString::from));
        }
        keys.push(unbroken(&if writing == Writing::Java { java_key_name(key) } else { mac_key_name(key) }));
    }
    keys
}

/// `replaceSpacesWithNonBreakSpaces`.
fn unbroken(name: &str) -> SharedString {
    name.replace(' ', "\u{A0}").into()
}

/// `getMacKeyString`, else `KeyEvent.getKeyText` on macOS.
fn mac_key_name(key: &str) -> String {
    match key {
        "enter" => "\u{21A9} Return".into(),
        "backspace" => "\u{232B} Del".into(),
        "escape" => "\u{238B} Esc".into(),
        "tab" => "\u{21E5} Tab".into(),
        key => awt_mac_key_text(key),
    }
}

/// `KeyEvent.getKeyText` on macOS.
fn awt_mac_key_text(key: &str) -> String {
    match key {
        "space" => "\u{2423}".into(),
        "numpad_add" => "\u{2328} +".into(),
        "numpad_subtract" => "\u{2328} -".into(),
        "numpad_divide" => "\u{2328} /".into(),
        key if !key.starts_with("numpad_") && key.starts_with("numpad") => format!("\u{2328}-{}", &key["numpad".len()..]),
        key => mac_key_text(key),
    }
}

/// `getLinuxWinKeyString`, `KeyEvent.getKeyText` naming nearly all signs in words.
fn java_key_name(key: &str) -> String {
    let name = match key {
        "left" => "\u{2190}",
        "right" => "\u{2192}",
        "up" => "\u{2191}",
        "down" => "\u{2193}",
        "." => "Period",
        "/" => "Slash",
        ";" => "Semicolon",
        "=" => "Equals",
        "[" => "Open Bracket",
        "]" => "Close Bracket",
        "`" => "Back Quote",
        key => return java_key_text(key),
    };
    name.into()
}

fn prefix(held: (bool, bool, bool, bool), writing: Writing) -> String {
    let after = if writing == Writing::Symbols { "" } else { "+" };
    modifiers(held, writing).map(|modifier| format!("{modifier}{after}")).collect()
}

/// `MacKeymapUtil.getModifiersText`, `getSimplifiedMacKeyModifiersText` or `KeyEvent.getKeyModifiersText`, each in its order.
fn modifiers((ctrl, alt, shift, meta): (bool, bool, bool, bool), writing: Writing) -> impl Iterator<Item = &'static str> {
    let names = match writing {
        Writing::Symbols => [(ctrl, "\u{2303}"), (alt, "\u{2325}"), (shift, "\u{21E7}"), (meta, "\u{2318}")],
        Writing::Words => [(meta, "Cmd"), (ctrl, "Ctrl"), (alt, "Alt"), (shift, "Shift")],
        Writing::Java => [(meta, "Meta"), (ctrl, "Ctrl"), (alt, "Alt"), (shift, "Shift")],
    };
    names.into_iter().filter(|(held, _)| *held).map(|(_, name)| name)
}

fn key_text(key: &str, writing: Writing) -> String {
    match writing {
        Writing::Symbols => mac_key_text(key),
        Writing::Words => mac_key_word(key),
        Writing::Java => java_key_text(key),
    }
}

/// `getSimplifiedMacKeyText`, which leaves the keypad's digits and signs such as a comma to `KeyEvent.getKeyText` on macOS.
fn mac_key_word(key: &str) -> String {
    match key {
        "ctrl" => "Control".into(),
        "," | "-" | "'" => key.into(),
        "numpad_add" | "numpad_subtract" | "numpad_multiply" | "numpad_divide" => java_key_text(key),
        key if key.starts_with("numpad") => awt_mac_key_text(key),
        key => java_key_text(key),
    }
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
        "menu" => "Context Menu".into(),
        "ctrl" => "\u{2303}".into(),
        "alt" => "\u{2325}".into(),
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
        "menu" => "Context Menu".into(),
        "ctrl" => "Ctrl".into(),
        "alt" => "Alt".into(),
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
    fn texts_name_some_keys() {
        let keys = |strokes: &[Stroke], mac| named_keys(strokes, Writing::on(mac)).join("|").replace('\u{A0}', "_");
        assert_eq!(keys(&[(false, false, true, true, "a")], true), "\u{21E7}|\u{2318}|A");
        assert_eq!(keys(&[(false, true, false, false, "enter")], true), "\u{2325}|\u{21A9}_Return");
        assert_eq!(keys(&[(false, false, false, true, "k"), (false, false, false, false, "escape")], true), "\u{2318}|K|,|\u{238B}_Esc");
        assert_eq!(keys(&[(false, false, false, false, "numpad5")], true), "\u{2328}-5");
        assert_eq!(keys(&[(false, false, false, false, "numpad_multiply")], true), "\u{2328}_*");
        assert_eq!(keys(&[(true, false, true, false, "[")], false), "Ctrl|Shift|Open_Bracket");
        assert_eq!(keys(&[(false, true, false, false, "left")], false), "Alt|\u{2190}");
    }

    #[test]
    fn shortcuts_read_as_on_macos() {
        let text = |strokes: &[Stroke]| text(strokes, Writing::Symbols);
        assert_eq!(text(&[(false, true, false, false, "f3")]), "\u{2325}F3");
        assert_eq!(text(&[(false, false, true, true, "o")]), "\u{21E7}\u{2318}O");
        assert_eq!(text(&[(false, false, false, false, "f3")]), "F3");
        assert_eq!(keys(&[(true, false, true, false, "a")], Writing::Symbols), ["\u{2303}", "\u{21E7}", "A"]);
    }

    /// As IntelliJ writes them with "Use words instead of symbols for macOS keyboard shortcuts".
    #[test]
    fn shortcuts_read_in_words_on_macos() {
        let text = |strokes: &[Stroke]| text(strokes, Writing::Words);
        assert_eq!(text(&[(true, true, true, true, "backspace")]), "Cmd+Ctrl+Alt+Shift+Backspace");
        assert_eq!(text(&[(false, false, false, true, ",")]), "Cmd+,");
        assert_eq!(text(&[(false, false, false, true, "k"), (false, false, false, true, "numpad5")]), "Cmd+K, Cmd+\u{2328}-5");
        assert_eq!(text(&[(false, false, false, false, "ctrl")]), "Control");
        assert_eq!(keys(&[(false, false, true, true, "enter")], Writing::Words), ["Cmd", "Shift", "Enter"]);
        let named = named_keys(&[(true, true, false, true, "enter")], Writing::Words).join("|").replace('\u{A0}', "_");
        assert_eq!(named, "\u{2303}_Ctrl|\u{2325}_Opt|\u{2318}_Cmd|\u{21A9}_Return");
    }

    /// The Presentation Assistant's texts in the other system's keymap.
    #[test]
    fn shortcuts_read_as_on_another_system() {
        let clone_caret = |held: &'static str| [(false, false, false, false, held), (held == "ctrl", held == "alt", false, false, "down")];
        assert_eq!(text_on(&clone_caret("alt"), true, true), "\u{2325}, \u{2325}\u{2193}");
        assert_eq!(text_on(&clone_caret("ctrl"), false, true), "\u{2303}, Ctrl+\u{2193}");
        assert_eq!(text_on(&clone_caret("ctrl"), false, false), "Ctrl, Ctrl+Down");
        assert_eq!(text_on(&[(true, false, false, false, "numpad_add")], false, true), "Ctrl+\u{2328} +");
        assert_eq!(text_on(&[(true, true, false, false, "space")], false, true), "Ctrl+Alt+\u{2423}");
    }

    /// The texts of IntelliJ's main menu on Windows.
    #[test]
    fn shortcuts_read_as_on_windows() {
        let text = |strokes: &[Stroke]| text(strokes, Writing::Java);
        assert_eq!(text(&[(true, true, true, false, "insert")]), "Ctrl+Alt+Shift+Insert");
        assert_eq!(text(&[(true, true, false, false, "s")]), "Ctrl+Alt+S");
        assert_eq!(text(&[(true, false, false, false, "numpad_subtract")]), "Ctrl+NumPad -");
        assert_eq!(text(&[(true, false, false, false, "k"), (true, false, false, false, "c")]), "Ctrl+K, Ctrl+C");
        assert_eq!(keys(&[(true, false, true, false, "pageup")], Writing::Java), ["Ctrl", "Shift", "Page Up"]);
        assert_eq!(prefix((false, true, true, false), Writing::Java), "Alt+Shift+");
    }
}
