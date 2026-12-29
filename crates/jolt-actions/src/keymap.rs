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

    /// The stroke of a key typed with these modifiers, as a keymap names it: gpui gives a digit or
    /// sign typed with Shift as the character it makes (`{`), a keymap as the key with Shift
    /// (`shift OPEN_BRACKET`). None for a modifier alone.
    pub fn typed(ctrl: bool, alt: bool, shift: bool, meta: bool, key: &str) -> Option<Self> {
        if matches!(key, "" | "shift" | "control" | "alt" | "platform" | "function") {
            return None;
        }
        let unshifted = SHIFTED.iter().find(|(_, shifted)| *shifted == key).map(|(key, _)| *key);
        Some(KeyStroke { ctrl, alt, shift: shift || unshifted.is_some(), meta, key: unshifted.unwrap_or(key).to_owned() })
    }

    /// The other way gpui may report this stroke: a digit or sign with Shift as the character it
    /// makes on a US keyboard.
    pub fn shifted(&self) -> Option<Self> {
        let (_, shifted) = SHIFTED.iter().find(|(key, _)| self.shift && *key == self.key)?;
        Some(KeyStroke { shift: false, key: (*shifted).to_owned(), ..self.clone() })
    }

    /// Port of `MacOSDefaultKeymap.mapModifiers`: a shortcut a macOS keymap inherits from a
    /// non-macOS parent uses Command where the parent uses Control, and the other way round.
    pub fn swap_control_and_meta(&self) -> Self {
        KeyStroke { ctrl: self.meta, meta: self.ctrl, ..self.clone() }
    }
}

/// The digits and signs of a US keyboard, and what each makes with Shift.
const SHIFTED: [(&str, &str); 21] = [
    ("`", "~"),
    ("1", "!"),
    ("2", "@"),
    ("3", "#"),
    ("4", "$"),
    ("5", "%"),
    ("6", "^"),
    ("7", "&"),
    ("8", "*"),
    ("9", "("),
    ("0", ")"),
    ("-", "_"),
    ("=", "+"),
    ("[", "{"),
    ("]", "}"),
    ("\\", "|"),
    (";", ":"),
    ("'", "\""),
    (",", "<"),
    (".", ">"),
    ("/", "?"),
];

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
        "CONTEXT_MENU" => "menu",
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
    /// The shortcut in gpui's syntax, then the other ways gpui may report its strokes.
    pub fn typed_forms(&self) -> Vec<String> {
        let forms = |stroke: &KeyStroke| [Some(stroke.to_string()), stroke.shifted().map(|stroke| stroke.to_string())];
        let first = forms(&self.first).into_iter().flatten();
        match &self.second {
            None => first.collect(),
            Some(second) => {
                first.flat_map(|first| forms(second).into_iter().flatten().map(move |second| format!("{first} {second}"))).collect()
            }
        }
    }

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

/// A mouse button pressed with modifiers (`MouseShortcut`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MouseShortcut {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
    /// 1 is the left button, 2 the middle one, 3 the right one.
    pub button: u8,
    pub clicks: u8,
}

impl MouseShortcut {
    /// `KeymapUtil.parseMouseShortcut`; none for a press of a trackpad ("Force touch").
    fn parse(text: &str) -> Option<Self> {
        let mut shortcut = Self { ctrl: false, alt: false, shift: false, meta: false, button: 0, clicks: 1 };
        for token in text.split_whitespace() {
            match token {
                "shift" => shortcut.shift = true,
                "control" | "ctrl" => shortcut.ctrl = true,
                "meta" => shortcut.meta = true,
                "alt" => shortcut.alt = true,
                "doubleClick" => shortcut.clicks = 2,
                button => shortcut.button = button.strip_prefix("button")?.parse().ok()?,
            }
        }
        (shortcut.button > 0).then_some(shortcut)
    }

    fn swap_control_and_meta(self) -> Self {
        Self { ctrl: self.meta, meta: self.ctrl, ..self }
    }
}

/// One keymap file, plus the shortcuts action descriptors add to it.
#[derive(Clone, Debug, Default)]
pub struct Keymap {
    pub name: String,
    pub parent: Option<String>,
    /// The keymap's own shortcuts. An action listed here replaces what the parent has for it.
    pub shortcuts: HashMap<String, Vec<Shortcut>>,
    mouse: HashMap<String, Vec<MouseShortcut>>,
}

impl Keymap {
    pub fn parse(xml: &str) -> Result<Self, roxmltree::Error> {
        let document = roxmltree::Document::parse(xml)?;
        let root = document.root_element();
        let mut keymap = Keymap {
            name: root.attribute("name").unwrap_or_default().to_owned(),
            parent: root.attribute("parent").map(str::to_owned),
            shortcuts: HashMap::new(),
            mouse: HashMap::new(),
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
            let mouse = action.children().filter(|node| node.has_tag_name("mouse-shortcut"));
            let mouse = mouse.filter_map(|shortcut| MouseShortcut::parse(shortcut.attribute("keystroke")?)).collect();
            keymap.mouse.insert(id.to_owned(), mouse);
        }
        Ok(keymap)
    }

    /// A macOS keymap: its inherited shortcuts swap Control and Command (`MacOSDefaultKeymap`).
    fn is_mac(&self) -> bool {
        self.name.starts_with("Mac OS X")
    }
}

/// A keymap with its parents merged in.
#[derive(Clone, Debug, Default)]
pub struct ResolvedKeymap {
    pub name: String,
    shortcuts: HashMap<String, Vec<Shortcut>>,
    mouse: HashMap<String, Vec<MouseShortcut>>,
}

impl ResolvedKeymap {
    pub fn replace_shortcuts(&mut self, id: &str, shortcuts: Vec<Shortcut>) {
        self.shortcuts.insert(id.to_owned(), shortcuts);
    }

    /// Resolves the keymap called `name` from `keymaps`.
    pub fn resolve(name: &str, keymaps: &[Keymap]) -> Option<Self> {
        let keymap = keymaps.iter().find(|keymap| keymap.name == name)?;
        let (mut shortcuts, mut mouse) = match &keymap.parent {
            Some(parent) => {
                let parent = Self::resolve(parent, keymaps)?;
                let convert = keymap.is_mac() && !keymaps.iter().any(|k| k.name == parent.name && k.is_mac());
                let mouse = parent.mouse.into_iter().map(|(id, list)| {
                    let list = if convert { list.into_iter().map(MouseShortcut::swap_control_and_meta).collect() } else { list };
                    (id, list)
                });
                let mouse: HashMap<_, _> = mouse.collect();
                let shortcuts: HashMap<_, _> = parent
                    .shortcuts
                    .into_iter()
                    .map(|(id, list)| {
                        let list = if convert { list.iter().map(Shortcut::swap_control_and_meta).collect() } else { list };
                        (id, list)
                    })
                    .collect();
                (shortcuts, mouse)
            }
            None => Default::default(),
        };
        shortcuts.extend(keymap.shortcuts.clone());
        mouse.extend(keymap.mouse.clone());
        Some(Self { name: name.to_owned(), shortcuts, mouse })
    }

    /// The actions a click performs (`Keymap.getActionIds`), in no particular order.
    pub fn clicked(&self, shortcut: MouseShortcut) -> impl Iterator<Item = &str> {
        self.mouse.iter().filter(move |(_, list)| list.contains(&shortcut)).map(|(id, _)| id.as_str())
    }

    /// The clicks that perform an action.
    pub fn clicks(&self, action_id: &str) -> &[MouseShortcut] {
        self.mouse.get(action_id).map(Vec::as_slice).unwrap_or_default()
    }

    pub fn shortcuts(&self, action_id: &str) -> &[Shortcut] {
        self.shortcuts.get(action_id).map(Vec::as_slice).unwrap_or_default()
    }

    /// The shortcut that a text names for the action (`ShortcutsRenderingUtil.getShortcutByActionId`): the one added last to those of
    /// `parent`, the keymap that the user's own is made from, else the first that isn't on the number pad.
    pub fn shortcut_in_texts(&self, action_id: &str, parent: &Self) -> Option<&Shortcut> {
        let shortcuts = self.shortcuts(action_id);
        let added = shortcuts.iter().rev().find(|shortcut| !parent.shortcuts(action_id).contains(shortcut));
        added.or_else(|| shortcuts.iter().find(|shortcut| !shortcut.first.key.starts_with("numpad"))).or(shortcuts.first())
    }

    /// The ids of the actions with shortcuts.
    pub fn action_ids(&self) -> impl Iterator<Item = &str> {
        self.shortcuts.iter().filter(|(_, list)| !list.is_empty()).map(|(id, _)| id.as_str())
    }

    /// Whether the keymap or one it inherits from lists the action, with shortcuts or without.
    pub fn lists(&self, action_id: &str) -> bool {
        self.shortcuts.contains_key(action_id)
    }

    /// The keymap with each bound action given its source's shortcuts where it lists none of its
    /// own (`KeymapImpl.getOwnOrBoundShortcuts`).
    pub fn bound(&self, bindings: &[(String, String)]) -> Self {
        let mut bound = self.clone();
        for (action, _) in bindings {
            // A source may use another's shortcuts itself.
            let mut source = action.as_str();
            for _ in 0..bindings.len() {
                if self.lists(source) {
                    break;
                }
                let Some((_, next)) = bindings.iter().find(|(id, _)| id == source) else { break };
                source = next;
            }
            if let Some(shortcuts) = self.shortcuts.get(source) {
                bound.shortcuts.insert(action.clone(), shortcuts.clone());
            }
        }
        bound
    }
}

/// `String.hashCode`.
pub fn java_hash(text: &str) -> i32 {
    text.encode_utf16().fold(0i32, |hash, unit| hash.wrapping_mul(31).wrapping_add(unit as i32))
}

/// Puts items in the order a `java.util.HashMap` they were added to one by one lists them: by
/// their key's place in its table, which doubles from 16 once three quarters full.
pub fn sort_as_hash_map<T>(items: &mut [T], key: impl Fn(&T) -> &str) {
    let mut capacity = 16;
    while items.len() * 4 > capacity * 3 {
        capacity *= 2;
    }
    items.sort_by_key(|item| {
        let hash = java_hash(key(item)) as u32;
        (hash ^ (hash >> 16)) as usize & (capacity - 1)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_name_the_users_newest_shortcut() {
        let keymap = |shortcuts: &[&str]| {
            let shortcuts: String = shortcuts.iter().map(|keys| format!(r#"<keyboard-shortcut first-keystroke="{keys}"/>"#)).collect();
            let keymap = Keymap::parse(&format!(r#"<keymap name="Some"><action id="Look">{shortcuts}</action></keymap>"#)).unwrap();
            ResolvedKeymap::resolve("Some", &[keymap]).unwrap()
        };
        let named = |shortcuts: &[&str], parent: &[&str]| {
            keymap(shortcuts).shortcut_in_texts("Look", &keymap(parent)).map(|shortcut| shortcut.first.key.clone())
        };
        let bundled = ["ctrl ADD", "ctrl F", "ctrl G"];
        assert_eq!(named(&bundled, &bundled).as_deref(), Some("f"), "not the number pad's");
        assert_eq!(named(&["ctrl ADD"], &["ctrl ADD"]).as_deref(), Some("numpad_add"));
        assert_eq!(named(&["ctrl F", "alt A", "alt B"], &bundled).as_deref(), Some("b"));
        assert_eq!(named(&["ctrl G"], &bundled).as_deref(), Some("g"));
        assert_eq!(named(&[], &bundled), None);
    }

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
    fn typed_strokes_name_the_key() {
        let typed = KeyStroke::typed(false, false, false, true, "{").unwrap();
        assert_eq!(typed, KeyStroke::parse("meta shift OPEN_BRACKET").unwrap());
        assert_eq!(typed.shifted().unwrap().to_string(), "cmd-{");
        assert_eq!(Shortcut { first: typed, second: None }.typed_forms(), ["shift-cmd-[", "cmd-{"]);
        assert_eq!(KeyStroke::typed(false, false, true, false, "a").unwrap(), KeyStroke::parse("shift A").unwrap());
        assert_eq!(KeyStroke::typed(false, false, true, false, "shift"), None);
    }

    #[test]
    fn mouse_shortcuts_convert_too() {
        let parent = Keymap::parse(
            r#"<keymap name="$default"><action id="Go"><mouse-shortcut keystroke="ctrl shift button1"/></action>
               <action id="Look"><mouse-shortcut keystroke="ctrl button1"/></action></keymap>"#,
        )
        .unwrap();
        let mac = Keymap::parse(
            r#"<keymap name="Mac OS X 10.5+" parent="$default"><action id="Look"><mouse-shortcut keystroke="alt button2 doubleClick"/>
               <mouse-shortcut keystroke="Force touch"/></action></keymap>"#,
        )
        .unwrap();
        let resolved = ResolvedKeymap::resolve("Mac OS X 10.5+", &[parent, mac]).unwrap();
        let clicked = |text| resolved.clicked(MouseShortcut::parse(text).unwrap()).collect::<Vec<_>>();
        assert_eq!(clicked("meta shift button1"), ["Go"]);
        assert_eq!(clicked("alt button2 doubleClick"), ["Look"]);
        assert!(clicked("ctrl shift button1").is_empty() && clicked("meta button1").is_empty());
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
