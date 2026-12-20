// Copyright 2000-2026 JetBrains s.r.o. Use of this source code is governed by the Apache 2.0 license that can be found in the LICENSE file.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/openapi/keymap/impl/MacOSDefaultKeymap.kt.

//! Keymaps: shortcuts by action id, read from IntelliJ's keymap XML files.

use std::collections::HashMap;
use std::fmt;

/// One key press with modifiers. `key` uses gpui's key names (`a`, `f5`, `backspace`, `/`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct KeyStroke {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
    pub key: String,
}

impl KeyStroke {
    /// Parses `javax.swing.KeyStroke` syntax, for example `meta shift O` or `control BACK_SPACE`.
    /// Returns `None` for keys gpui has no name for (such as numeric keypad keys) and for key
    /// release strokes.
    pub fn parse(text: &str) -> Option<Self> {
        let mut stroke = KeyStroke { ctrl: false, alt: false, shift: false, meta: false, key: String::new() };
        let mut tokens = text.split_whitespace().peekable();
        while let Some(token) = tokens.next() {
            match token {
                "shift" => stroke.shift = true,
                "control" | "ctrl" => stroke.ctrl = true,
                "meta" => stroke.meta = true,
                "alt" => stroke.alt = true,
                "altGraph" | "released" => return None,
                "pressed" => {}
                "typed" => {
                    let typed = tokens.next()?;
                    stroke.key = typed.to_lowercase();
                    return Some(stroke);
                }
                key => {
                    stroke.key = key_name(key)?.to_owned();
                    return Some(stroke);
                }
            }
        }
        None
    }

    /// Port of `MacOSDefaultKeymap.mapModifiers`: a shortcut a macOS keymap inherits from a
    /// non-macOS parent uses Command where the parent uses Control, and the other way round.
    pub fn swap_control_and_meta(&self) -> Self {
        KeyStroke { ctrl: self.meta, meta: self.ctrl, ..self.clone() }
    }
}

/// gpui keystroke syntax: `cmd-shift-o`.
impl fmt::Display for KeyStroke {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.ctrl {
            f.write_str("ctrl-")?;
        }
        if self.alt {
            f.write_str("alt-")?;
        }
        if self.shift {
            f.write_str("shift-")?;
        }
        if self.meta {
            f.write_str("cmd-")?;
        }
        f.write_str(&self.key)
    }
}

/// Maps a `java.awt.event.KeyEvent` key name (`VK_` without the prefix) to gpui's name.
fn key_name(name: &str) -> Option<&'static str> {
    const LETTERS: &str = "abcdefghijklmnopqrstuvwxyz";
    const DIGITS: &str = "0123456789";
    if name.len() == 1 {
        let c = name.chars().next()?.to_ascii_lowercase();
        if let Some(index) = LETTERS.find(c) {
            return Some(&LETTERS[index..index + 1]);
        }
        if let Some(index) = DIGITS.find(c) {
            return Some(&DIGITS[index..index + 1]);
        }
    }
    if let Some(number) = name.strip_prefix(['F', 'f']).and_then(|n| n.parse::<usize>().ok()) {
        const F_KEYS: [&str; 24] = [
            "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12", "f13", "f14", "f15", "f16", "f17", "f18", "f19",
            "f20", "f21", "f22", "f23", "f24",
        ];
        return F_KEYS.get(number.checked_sub(1)?).copied();
    }
    // Key names are matched regardless of case (`KeyStrokeAdapter` looks them up lowercased): the
    // keymaps write "alt down" as well as "alt DOWN".
    Some(match name.to_ascii_uppercase().as_str() {
        "ENTER" => "enter",
        "BACK_SPACE" => "backspace",
        "TAB" => "tab",
        "ESCAPE" => "escape",
        "SPACE" => "space",
        "DELETE" => "delete",
        "INSERT" => "insert",
        "HOME" => "home",
        "END" => "end",
        "PAGE_UP" => "pageup",
        "PAGE_DOWN" => "pagedown",
        "UP" => "up",
        "DOWN" => "down",
        "LEFT" => "left",
        "RIGHT" => "right",
        "SLASH" => "/",
        "BACK_SLASH" => "\\",
        "COMMA" => ",",
        "PERIOD" => ".",
        "SEMICOLON" => ";",
        "EQUALS" => "=",
        "MINUS" => "-",
        "OPEN_BRACKET" => "[",
        "CLOSE_BRACKET" => "]",
        "QUOTE" => "'",
        "BACK_QUOTE" => "`",
        // The numeric keypad's keys, named apart from the main keys they share signs with (and
        // without gpui's separators), so their shortcuts keep their places in the keymap.
        "ADD" => "numpad_add",
        "SUBTRACT" => "numpad_subtract",
        "MULTIPLY" => "numpad_multiply",
        "DIVIDE" => "numpad_divide",
        "NUMPAD0" => "numpad0",
        "NUMPAD1" => "numpad1",
        "NUMPAD2" => "numpad2",
        "NUMPAD3" => "numpad3",
        "NUMPAD4" => "numpad4",
        "NUMPAD5" => "numpad5",
        "NUMPAD6" => "numpad6",
        "NUMPAD7" => "numpad7",
        "NUMPAD8" => "numpad8",
        "NUMPAD9" => "numpad9",
        _ => return None,
    })
}

/// A keyboard shortcut: one key stroke, or two pressed one after the other.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Shortcut {
    pub first: KeyStroke,
    pub second: Option<KeyStroke>,
}

impl Shortcut {
    pub fn parse(first: &str, second: Option<&str>) -> Option<Self> {
        let first = KeyStroke::parse(first)?;
        let second = match second {
            Some(text) => Some(KeyStroke::parse(text)?),
            None => None,
        };
        Some(Shortcut { first, second })
    }

    fn swap_control_and_meta(&self) -> Self {
        Shortcut { first: self.first.swap_control_and_meta(), second: self.second.as_ref().map(KeyStroke::swap_control_and_meta) }
    }
}

/// gpui keystroke syntax; two strokes are separated by a space.
impl fmt::Display for Shortcut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.first)?;
        if let Some(second) = &self.second {
            write!(f, " {second}")?;
        }
        Ok(())
    }
}

/// One keymap file, plus the shortcuts action descriptors add to it.
#[derive(Clone, Debug, Default)]
pub struct Keymap {
    pub name: String,
    pub parent: Option<String>,
    /// The keymap's own shortcuts. An action listed here replaces what the parent has for it.
    pub shortcuts: HashMap<String, Vec<Shortcut>>,
}

impl Keymap {
    pub fn parse(xml: &str) -> Result<Self, roxmltree::Error> {
        let document = roxmltree::Document::parse(xml)?;
        let root = document.root_element();
        let mut keymap = Keymap {
            name: root.attribute("name").unwrap_or_default().to_owned(),
            parent: root.attribute("parent").map(str::to_owned),
            shortcuts: HashMap::new(),
        };
        // `KeymapImpl.readExternal` puts each action element's shortcuts: a later element for the
        // same action replaces an earlier one (the macOS keymap lists FindNext twice).
        for action in root.children().filter(|node| node.has_tag_name("action")) {
            let Some(id) = action.attribute("id") else { continue };
            let mut shortcuts = Vec::new();
            for shortcut in action.children().filter(|node| node.has_tag_name("keyboard-shortcut")) {
                let parsed =
                    shortcut.attribute("first-keystroke").and_then(|first| Shortcut::parse(first, shortcut.attribute("second-keystroke")));
                if let Some(parsed) = parsed {
                    shortcuts.push(parsed);
                }
            }
            keymap.shortcuts.insert(id.to_owned(), shortcuts);
        }
        Ok(keymap)
    }

    /// A macOS keymap: its inherited shortcuts swap Control and Command (`MacOSDefaultKeymap`).
    fn is_mac(&self) -> bool {
        self.name.starts_with("Mac OS X") || self.name.starts_with("macOS")
    }
}

/// A keymap with its parents merged in.
#[derive(Clone, Debug, Default)]
pub struct ResolvedKeymap {
    pub name: String,
    shortcuts: HashMap<String, Vec<Shortcut>>,
}

impl ResolvedKeymap {
    pub fn replace_shortcuts(&mut self, id: &str, shortcuts: Vec<Shortcut>) {
        self.shortcuts.insert(id.to_owned(), shortcuts);
    }

    /// Resolves the keymap called `name` from `keymaps`.
    pub fn resolve(name: &str, keymaps: &[Keymap]) -> Option<Self> {
        let keymap = keymaps.iter().find(|keymap| keymap.name == name)?;
        let mut shortcuts = match &keymap.parent {
            Some(parent) => {
                let parent = Self::resolve(parent, keymaps)?;
                let convert = keymap.is_mac() && !keymaps.iter().any(|k| k.name == parent.name && k.is_mac());
                parent
                    .shortcuts
                    .into_iter()
                    .map(|(id, list)| {
                        let list = if convert { list.iter().map(Shortcut::swap_control_and_meta).collect() } else { list };
                        (id, list)
                    })
                    .collect()
            }
            None => HashMap::new(),
        };
        for (id, list) in &keymap.shortcuts {
            shortcuts.insert(id.clone(), list.clone());
        }
        Some(Self { name: name.to_owned(), shortcuts })
    }

    pub fn shortcuts(&self, action_id: &str) -> &[Shortcut] {
        self.shortcuts.get(action_id).map(Vec::as_slice).unwrap_or_default()
    }

    /// The ids of the actions with shortcuts.
    pub fn action_ids(&self) -> impl Iterator<Item = &str> {
        self.shortcuts.iter().filter(|(_, list)| !list.is_empty()).map(|(id, _)| id.as_str())
    }

    /// Gives each bound action its source's shortcuts where it has none of its own
    /// (`KeymapImpl.getOwnOrBoundShortcuts`).
    pub fn bind(&mut self, bindings: &[(String, String)]) {
        for (action, source) in bindings {
            if self.shortcuts.get(action).is_none_or(Vec::is_empty)
                && let Some(shortcuts) = self.shortcuts.get(source).cloned()
            {
                self.shortcuts.insert(action.clone(), shortcuts);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_later_action_element_replaces_an_earlier_one() {
        let keymap = Keymap::parse(
            r#"<keymap name="k"><action id="FindNext"><keyboard-shortcut first-keystroke="F3"/></action>
               <action id="FindNext"><keyboard-shortcut first-keystroke="meta G"/></action></keymap>"#,
        )
        .unwrap();
        let shortcuts: Vec<String> = keymap.shortcuts["FindNext"].iter().map(|s| s.to_string()).collect();
        assert_eq!(shortcuts, ["cmd-g"]);
    }

    #[test]
    fn parses_key_strokes() {
        assert_eq!(KeyStroke::parse("meta shift O").unwrap().to_string(), "shift-cmd-o");
        assert_eq!(KeyStroke::parse("control alt BACK_SPACE").unwrap().to_string(), "ctrl-alt-backspace");
        assert_eq!(KeyStroke::parse("F12").unwrap().to_string(), "f12");
        assert_eq!(KeyStroke::parse("meta SLASH").unwrap().to_string(), "cmd-/");
        assert_eq!(KeyStroke::parse("control NUMPAD5").unwrap().to_string(), "ctrl-numpad5");
        assert_eq!(KeyStroke::parse("control ADD").unwrap().to_string(), "ctrl-numpad_add");
        assert_eq!(KeyStroke::parse("alt down").unwrap().to_string(), "alt-down");
    }

    #[test]
    fn mac_keymap_converts_inherited_shortcuts() {
        let parent = Keymap::parse(
            r#"<keymap name="$default"><action id="SaveAll"><keyboard-shortcut first-keystroke="control S"/></action>
               <action id="Find"><keyboard-shortcut first-keystroke="control F"/></action></keymap>"#,
        )
        .unwrap();
        let mac = Keymap::parse(
            r#"<keymap name="Mac OS X 10.5+" parent="$default"><action id="Find"><keyboard-shortcut first-keystroke="meta F"/></action></keymap>"#,
        )
        .unwrap();
        let resolved = ResolvedKeymap::resolve("Mac OS X 10.5+", &[parent, mac]).unwrap();
        assert_eq!(resolved.shortcuts("SaveAll")[0].to_string(), "cmd-s");
        assert_eq!(resolved.shortcuts("Find")[0].to_string(), "cmd-f");
    }
}
