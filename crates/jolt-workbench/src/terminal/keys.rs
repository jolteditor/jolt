// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/terminal/frontend/src/com/intellij/terminal/frontend/session/ghostty/TerminalEmulatorKeyEventEncoder.kt
// - plugins/terminal/frontend/src/com/intellij/terminal/frontend/view/impl/TerminalEventDispatcher.kt (ALLOWED_ACTION_IDS)

//! The keys that a terminal sends to its program.

use gpui::Keystroke;
use jolt_terminal::{Key, KeyAction, KeyEvent, Modifiers};

/// The key context of terminals.
pub const KEY_CONTEXT: &str = "Terminal";

/// The terminal's own actions, which only have their shortcuts there.
pub const ACTIONS: &[&str] = &[
    "Terminal.CopySelectedText",
    "Terminal.Paste",
    "Terminal.SelectAll",
    "Terminal.ClearBuffer",
    "Terminal.LineUp",
    "Terminal.LineDown",
    "Terminal.PageUp",
    "Terminal.PageDown",
    "Terminal.NewTab",
    "Terminal.CloseTab",
    "Terminal.MoveToolWindowTabLeft",
    "Terminal.MoveToolWindowTabRight",
    "Terminal.SwitchFocusToEditor",
    "Terminal.RenameSession",
];

/// Actions of the IDE whose shortcuts work in a terminal. The keys of all others go to its program.
const ALLOWED: &[&str] = &[
    "ActivateTerminalToolWindow",
    "ActivateProjectToolWindow",
    "ActivateFavoritesToolWindow",
    "ActivateBookmarksToolWindow",
    "ActivateFindToolWindow",
    "ActivateRunToolWindow",
    "ActivateDebugToolWindow",
    "ActivateProblemsViewToolWindow",
    "ActivateTODOToolWindow",
    "ActivateStructureToolWindow",
    "ActivateHierarchyToolWindow",
    "ActivateServicesToolWindow",
    "ActivateCommitToolWindow",
    "ActivateVersionControlToolWindow",
    "HideActiveWindow",
    "HideAllWindows",
    "NextWindow",
    "PreviousWindow",
    "NextProjectWindow",
    "PreviousProjectWindow",
    "ShowBookmarks",
    "ShowTypeBookmarks",
    "FindInPath",
    "GotoBookmark0",
    "GotoBookmark1",
    "GotoBookmark2",
    "GotoBookmark3",
    "GotoBookmark4",
    "GotoBookmark5",
    "GotoBookmark6",
    "GotoBookmark7",
    "GotoBookmark8",
    "GotoBookmark9",
    "GotoAction",
    "GotoFile",
    "GotoClass",
    "GotoSymbol",
    "Vcs.Push",
    "ShowSettings",
    "Switcher",
    "ResizeToolWindowLeft",
    "ResizeToolWindowRight",
    "ResizeToolWindowUp",
    "ResizeToolWindowDown",
    "MaximizeToolWindow",
    "ShowContent",
    "TW.CloseOtherTabs",
    "TW.CloseAllTabs",
    "TW.SplitRight",
    "TW.SplitDown",
    "TW.SplitAndMoveRight",
    "TW.SplitAndMoveDown",
    "TW.Unsplit",
    "TW.MoveToNextSplitter",
    "TW.MoveToPreviousSplitter",
    // Jolt's own.
    "FocusProjectList",
];

/// Whether a shortcut of the IDE works in a terminal. Programs don't get keys with Cmd, so its shortcuts all work.
pub fn is_allowed(id: &str, has_command: bool) -> bool {
    // Elsewhere Alt+Left and Alt+Right belong to these, which shells use to move by a word.
    let only_on_mac = matches!(id, "CheckinProject" | "NextTab" | "PreviousTab");
    has_command || ALLOWED.contains(&id) || cfg!(target_os = "macos") && only_on_mac
}

/// The characters with Shift on a US keyboard, and those without.
const SHIFTED: (&str, &str) = ("~!@#$%^&*()_+{}|:\"<>?", "`1234567890-=[]\\;',./");

/// The key at the place of a character on a US keyboard.
fn key_of(character: char) -> Key {
    const LETTERS: [Key; 26] = {
        use Key::*;
        [A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z]
    };
    const DIGITS: [Key; 10] = {
        use Key::*;
        [Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9]
    };
    match character {
        'a'..='z' => LETTERS[character as usize - 'a' as usize],
        '0'..='9' => DIGITS[character as usize - '0' as usize],
        '`' => Key::Backquote,
        '\\' => Key::Backslash,
        '[' => Key::BracketLeft,
        ']' => Key::BracketRight,
        ',' => Key::Comma,
        '=' => Key::Equal,
        '-' => Key::Minus,
        '.' => Key::Period,
        '\'' => Key::Quote,
        ';' => Key::Semicolon,
        '/' => Key::Slash,
        ' ' => Key::Space,
        _ => Key::Unidentified,
    }
}

fn named(name: &str) -> Option<Key> {
    Some(match name {
        "enter" => Key::Enter,
        "tab" => Key::Tab,
        "escape" => Key::Escape,
        "backspace" => Key::Backspace,
        "delete" => Key::Delete,
        "insert" => Key::Insert,
        "up" => Key::ArrowUp,
        "down" => Key::ArrowDown,
        "left" => Key::ArrowLeft,
        "right" => Key::ArrowRight,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        "menu" => Key::ContextMenu,
        _ => {
            let number: u8 = name.strip_prefix('f')?.parse().ok()?;
            return (1..=25).contains(&number).then(|| Key::named(&format!("F{number}")));
        }
    })
}

/// `None` for keys that don't go to the program: those with Cmd, modifiers alone, and those that start a composed character.
pub(super) fn key_event(keystroke: &Keystroke, action: KeyAction) -> Option<KeyEvent> {
    let held = keystroke.modifiers;
    if held.platform {
        return None;
    }
    let mut modifiers = Modifiers::NONE;
    for (is_held, modifier) in [(held.shift, Modifiers::SHIFT), (held.control, Modifiers::CONTROL), (held.alt, Modifiers::ALT)] {
        if is_held {
            modifiers = modifiers | modifier;
        }
    }
    if let Some(key) = named(&keystroke.key) {
        return Some(KeyEvent { action, ..KeyEvent::new(key, modifiers) });
    }
    let name = if keystroke.key == "space" { " " } else { &keystroke.key };
    let mut characters = name.chars();
    let (Some(character), None) = (characters.next(), characters.next()) else { return None };
    // gpui gives "!" for Shift+1 on some systems, and "1" with Shift on others.
    let (with_shift, without) = SHIFTED;
    let unshifted = with_shift.chars().position(|shifted| shifted == character).and_then(|at| without.chars().nth(at));
    if unshifted.is_some() {
        modifiers = modifiers | Modifiers::SHIFT;
    }
    let unshifted = unshifted.unwrap_or(character).to_lowercase().next()?;
    let event = KeyEvent { action, unshifted: Some(unshifted), ..KeyEvent::new(key_of(unshifted), modifiers) };
    let typed = keystroke.key_char.as_deref().filter(|text| !text.chars().any(char::is_control));
    match typed {
        // Option on a Mac, or AltGr, which is reported as Ctrl+Alt.
        Some(text) if held.alt && (cfg!(target_os = "macos") || held.control) => {
            let consumed = if held.control { Modifiers::CONTROL | Modifiers::ALT } else { Modifiers::ALT };
            let consumed = if held.shift { consumed | Modifiers::SHIFT } else { consumed };
            Some(KeyEvent { text: text.into(), consumed, alt_types: true, ..event })
        }
        _ if held.control => Some(event),
        Some(text) => {
            let consumed = if modifiers.contains(Modifiers::SHIFT) { Modifiers::SHIFT } else { Modifiers::NONE };
            Some(KeyEvent { text: text.into(), consumed, ..event })
        }
        // Alt+letter types nothing on Linux and Windows.
        None if held.alt && !cfg!(target_os = "macos") => Some(KeyEvent { text: name.into(), ..event }),
        // Such as Option+E on a Mac, which adds an accent to the next letter.
        None => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(keys: &'static str, typed: Option<&str>) -> Option<KeyEvent> {
        let keystroke = Keystroke { key_char: typed.map(str::to_owned), ..Keystroke::parse(keys).unwrap() };
        key_event(&keystroke, KeyAction::Press)
    }

    #[test]
    fn keys_of_a_keystroke() {
        assert_eq!(event("a", Some("a")), Some(KeyEvent::typed(Key::A, "a")));
        assert_eq!(event("space", Some(" ")), Some(KeyEvent::typed(Key::Space, " ")));
        let shifted = |key, text: &str, unshifted| KeyEvent {
            unshifted: Some(unshifted),
            consumed: Modifiers::SHIFT,
            modifiers: Modifiers::SHIFT,
            ..KeyEvent::typed(key, text)
        };
        assert_eq!(event("shift-a", Some("A")), Some(shifted(Key::A, "A", 'a')));
        assert_eq!(event("!", Some("!")), Some(shifted(Key::Digit1, "!", '1')));
        assert_eq!(event("shift-1", Some("!")), Some(shifted(Key::Digit1, "!", '1')));
        let control_c = KeyEvent { unshifted: Some('c'), ..KeyEvent::new(Key::C, Modifiers::CONTROL) };
        assert_eq!(event("ctrl-c", None), Some(control_c));
        assert_eq!(event("shift-up", None), Some(KeyEvent::new(Key::ArrowUp, Modifiers::SHIFT)));
        assert_eq!(event("f12", None), Some(KeyEvent::new(Key::F12, Modifiers::NONE)));
        assert_eq!(event("enter", Some("\n")), Some(KeyEvent::new(Key::Enter, Modifiers::NONE)));
        assert_eq!(event("cmd-c", None), None);
        assert_eq!(event("shift", None), None);
        // A letter that isn't on a US keyboard.
        assert_eq!(event("é", Some("é")), Some(KeyEvent::typed(Key::Unidentified, "é")));
    }

    #[test]
    fn alt_types_or_modifies() {
        let typed = event("alt-s", Some("ß"));
        let at = event("ctrl-alt-q", Some("@")).unwrap();
        assert!(at.alt_types && at.text == "@" && at.consumed == Modifiers::CONTROL | Modifiers::ALT);
        if cfg!(target_os = "macos") {
            let typed = typed.unwrap();
            assert!(typed.alt_types && typed.text == "ß" && typed.consumed == Modifiers::ALT && typed.unshifted == Some('s'));
            assert_eq!(event("alt-e", None), None);
        } else {
            let alt_f = event("alt-f", None).unwrap();
            assert!(!alt_f.alt_types && alt_f.text == "f" && alt_f.modifiers == Modifiers::ALT);
        }
    }
}
