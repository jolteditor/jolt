// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/openapi/keymap/impl/SystemShortcuts.java.

//! macOS's own shortcuts, and the actions of a keymap that have one of them too.
//!
//! The shortcuts come from macOS's public settings: `com.apple.symbolichotkeys` for those of the
//! Keyboard settings, `CopySymbolicHotKeys` for which of them work, and `pbs` for the services'.

use jolt_actions::{ActionSystem, KeyStroke, Shortcut, sort_as_hash_map};
use serde_json::Value;

/// `NSEvent.ModifierFlags`, as the settings store them.
const SHIFT: i64 = 1 << 17;
const CONTROL: i64 = 1 << 18;
const OPTION: i64 = 1 << 19;
const COMMAND: i64 = 1 << 20;
const FUNCTION: i64 = 1 << 23;
/// No character, in the settings' parameters.
const NO_CHARACTER: i64 = 65535;

/// A hot key of the Keyboard settings.
struct HotKey {
    /// Its number in `com.apple.symbolichotkeys`.
    number: u16,
    /// Its name, which orders the conflicts.
    id: &'static str,
    description: &'static str,
    /// Its stroke until the user changes it, as the settings store one: a character, the key's code
    /// and the modifiers.
    default: (i64, i64, i64),
}

const fn hot_key(number: u16, id: &'static str, description: &'static str, default: (i64, i64, i64)) -> HotKey {
    HotKey { number, id, description, default }
}

/// The hot keys by their numbers. Where two have the same stroke, the later one is told.
const HOT_KEYS: [HotKey; 41] = [
    hot_key(7, "FocusMenuBar", "Move focus to the menu bar", (NO_CHARACTER, 120, CONTROL | FUNCTION)),
    hot_key(8, "FocusDock", "Move focus to the Dock", (NO_CHARACTER, 99, CONTROL | FUNCTION)),
    hot_key(9, "FocusActiveWindow", "Move focus to active or next window", (NO_CHARACTER, 118, CONTROL | FUNCTION)),
    hot_key(10, "FocusToolbar", "Move focus to window toolbar", (NO_CHARACTER, 96, CONTROL | FUNCTION)),
    hot_key(11, "FocusFloatingWindow", "Move focus to floating window", (NO_CHARACTER, 97, CONTROL | FUNCTION)),
    hot_key(12, "ToggleKeyboardAccess", "Turn keyboard access on or off", (NO_CHARACTER, 122, CONTROL | FUNCTION)),
    hot_key(13, "ChangeTabMode", "Change the way Tab moves focus", (NO_CHARACTER, 98, CONTROL | FUNCTION)),
    hot_key(28, "ScreenshotToFile", "Save picture of screen as a file", (51, 20, SHIFT | COMMAND)),
    hot_key(29, "ScreenshotToClipboard", "Copy picture of screen to the clipboard", (51, 20, SHIFT | CONTROL | COMMAND)),
    hot_key(30, "ScreenshotAreaToFile", "Save picture of selected area as a file", (52, 21, SHIFT | COMMAND)),
    hot_key(31, "ScreenshotAreaToClipboard", "Copy picture of selected area to the clipboard", (52, 21, SHIFT | CONTROL | COMMAND)),
    hot_key(32, "MissionControl", "Mission Control", (NO_CHARACTER, 126, CONTROL | FUNCTION)),
    hot_key(33, "ApplicationWindows", "Application windows", (NO_CHARACTER, 125, CONTROL | FUNCTION)),
    hot_key(52, "ToggleDockHiding", "Turn Dock hiding on/off", (100, 2, OPTION | COMMAND)),
    hot_key(57, "FocusStatusMenu", "Move focus to the status menus", (NO_CHARACTER, 100, CONTROL | FUNCTION)),
    hot_key(59, "ToggleVoiceOver", "Turn VoiceOver on or off", (NO_CHARACTER, 96, COMMAND | FUNCTION)),
    hot_key(60, "PreviousInputSource", "Select the previous input source", (32, 49, CONTROL)),
    hot_key(61, "NextInputSource", "Select next source in Input menu", (32, 49, CONTROL | OPTION)),
    hot_key(64, "ShowSpotlight", "Show Spotlight Search", (32, 49, COMMAND)),
    hot_key(65, "ShowFinderSearch", "Show Finder search window", (32, 49, OPTION | COMMAND)),
    hot_key(79, "MoveLeftSpace", "Move left a space", (NO_CHARACTER, 123, CONTROL | FUNCTION)),
    hot_key(81, "MoveRightSpace", "Move right a space", (NO_CHARACTER, 124, CONTROL | FUNCTION)),
    hot_key(118, "SwitchToDesktop1", "Switch to Desktop 1", (NO_CHARACTER, 18, CONTROL)),
    hot_key(119, "SwitchToDesktop2", "Switch to Desktop 2", (NO_CHARACTER, 19, CONTROL)),
    hot_key(120, "SwitchToDesktop3", "Switch to Desktop 3", (NO_CHARACTER, 20, CONTROL)),
    hot_key(121, "SwitchToDesktop4", "Switch to Desktop 4", (NO_CHARACTER, 21, CONTROL)),
    hot_key(159, "ShowContextualMenu", "Show contextual menu", (NO_CHARACTER, 36, CONTROL)),
    hot_key(162, "ShowAccessibilityControls", "Show Accessibility controls", (NO_CHARACTER, 96, OPTION | COMMAND | FUNCTION)),
    hot_key(184, "ScreenshotOptions", "Screenshot and recording options", (53, 23, SHIFT | COMMAND)),
    hot_key(233, "MinimizeWindow", "Windows: Minimize", (109, 46, COMMAND)),
    hot_key(237, "FillWindow", "Windows: Fill", (102, 3, CONTROL | FUNCTION)),
    hot_key(238, "CenterWindow", "Windows: Center", (99, 8, CONTROL | FUNCTION)),
    hot_key(239, "RestoreWindow", "Windows: Return to Previous Size", (114, 15, CONTROL | FUNCTION)),
    hot_key(240, "TileLeftHalf", "Windows: Tile Left Half", (NO_CHARACTER, 123, CONTROL | FUNCTION)),
    hot_key(241, "TileRightHalf", "Windows: Tile Right Half", (NO_CHARACTER, 124, CONTROL | FUNCTION)),
    hot_key(242, "TileTopHalf", "Windows: Tile Top Half", (NO_CHARACTER, 126, CONTROL | FUNCTION)),
    hot_key(243, "TileBottomHalf", "Windows: Tile Bottom Half", (NO_CHARACTER, 125, CONTROL | FUNCTION)),
    hot_key(248, "ArrangeLeftRight", "Windows: Arrange Left and Right", (NO_CHARACTER, 123, SHIFT | CONTROL | FUNCTION)),
    hot_key(249, "ArrangeRightLeft", "Windows: Arrange Right and Left", (NO_CHARACTER, 124, SHIFT | CONTROL | FUNCTION)),
    hot_key(250, "ArrangeTopBottom", "Windows: Arrange Top and Bottom", (NO_CHARACTER, 126, SHIFT | CONTROL | FUNCTION)),
    hot_key(251, "ArrangeBottomTop", "Windows: Arrange Bottom and Top", (NO_CHARACTER, 125, SHIFT | CONTROL | FUNCTION)),
];

/// The services macOS turns on with a shortcut, by their keys in `NSServicesStatus`.
const SERVICES: [(&str, &str); 6] = [
    (
        "com.apple.ChineseTextConverterService - Convert Text from Simplified to Traditional Chinese - convertTextToTraditionalChinese",
        "^$@c",
    ),
    (
        "com.apple.ChineseTextConverterService - Convert Text from Traditional to Simplified Chinese - convertTextToSimplifiedChinese",
        "^~$@c",
    ),
    ("com.apple.Safari - Search With %WebSearchProvider@ - searchWithWebSearchProvider", "$@l"),
    ("com.apple.Stickies - Make Sticky - makeStickyFromTextService", "$@y"),
    ("com.apple.Terminal - Open man Page in Terminal - openManPage", "$@m"),
    ("com.apple.Terminal - Search man Page Index in Terminal - searchManPages", "$@a"),
];

/// `addCustomShortcut`'s, on macOS Big Sur and later.
const TAB_WINDOWS: [(&str, &str); 2] = [("[", "Select Next Tab Window"), ("]", "Select Previous Tab Window")];

#[derive(Clone, Debug, PartialEq)]
pub struct SystemShortcut {
    id: String,
    pub stroke: KeyStroke,
    pub description: String,
}

/// `ConflictItem`: a system shortcut and the actions that have it.
#[derive(Clone, Debug, PartialEq)]
pub struct Conflict {
    pub stroke: KeyStroke,
    pub actions: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SystemShortcuts(Vec<SystemShortcut>);

impl SystemShortcuts {
    /// `readSystem`: the shortcuts as the system has them now; none off macOS.
    pub fn read() -> Self {
        #[cfg(target_os = "macos")]
        return Self::from_settings(&mac::hot_keys(), &mac::working_hot_keys(), &mac::services());
        #[cfg(not(target_os = "macos"))]
        Self::default()
    }

    /// The shortcuts in the settings' `AppleSymbolicHotKeys`, those of them that are in
    /// `CopySymbolicHotKeys`'s array and on, and those of `NSServicesStatus`.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn from_settings(hot_keys: &Value, working: &Value, services: &Value) -> Self {
        let mut shortcuts = Self::default();
        let working: Vec<(i64, i64)> = working.as_array().into_iter().flatten().filter_map(working_hot_key).collect();
        for hot_key in &HOT_KEYS {
            let setting = &hot_keys[hot_key.number.to_string()];
            let parameters = &setting["value"]["parameters"];
            let parameter = |index: usize, default: i64| parameters[index].as_i64().unwrap_or(default);
            let (character, code, modifiers) = hot_key.default;
            let (character, code, modifiers) = (parameter(0, character), parameter(1, code), parameter(2, modifiers));
            let on = setting["enabled"].as_bool().or(setting["enabled"].as_i64().map(|on| on != 0)).unwrap_or(true);
            if on
                && working.contains(&(code, modifiers))
                && let Some(stroke) = stroke(character, code, modifiers)
            {
                shortcuts.put(hot_key.id, stroke, hot_key.description);
            }
        }
        let default = |key: &str| SERVICES.iter().find(|(service, _)| *service == key).map(|(_, keys)| *keys);
        let changed = services.as_object().into_iter().flatten().filter(|(key, _)| default(key).is_none());
        for key in SERVICES.iter().map(|(key, _)| *key).chain(changed.map(|(key, _)| key.as_str())) {
            let status = &services[key];
            // Off when it is in neither menu.
            let off = |menu: &str| status[menu].as_i64() == Some(0) || status[menu].as_bool() == Some(false);
            if off("enabled_services_menu") && off("enabled_context_menu") {
                continue;
            }
            let keys = status["key_equivalent"].as_str().or(default(key));
            if let Some(stroke) = keys.and_then(key_equivalent) {
                shortcuts.put(key, stroke, service_name(key));
            }
        }
        for (key, description) in TAB_WINDOWS {
            let stroke = KeyStroke { ctrl: false, alt: false, shift: true, meta: true, key: key.to_owned() };
            if shortcuts.description(&stroke).is_none() {
                shortcuts.put(&format!("CustomShortcut_{description}"), stroke, description);
            }
        }
        shortcuts
    }

    /// Adds a shortcut in place of the one with its stroke.
    fn put(&mut self, id: &str, stroke: KeyStroke, description: impl Into<String>) {
        self.0.retain(|other| other.stroke != stroke);
        self.0.push(SystemShortcut { id: id.to_owned(), stroke, description: description.into() });
    }

    /// What the system does with a stroke (`createKeystroke2SysShortcutMap`).
    pub fn description(&self, stroke: &KeyStroke) -> Option<&str> {
        self.0.iter().find(|shortcut| shortcut.stroke == *stroke).map(|shortcut| shortcut.description.as_str())
    }

    /// `updateKeymapConflicts`, `getUnmutedKeymapConflicts`: the system's shortcuts that actions of
    /// `system` have too. For `bundled` and `edited` see [`ActionSystem::action_ids_with`].
    pub fn conflicts(&self, system: &ActionSystem, bundled: &ActionSystem, edited: &dyn Fn(&str) -> bool) -> Vec<Conflict> {
        let mut conflicts: Vec<(&str, Conflict)> = self
            .0
            .iter()
            .filter_map(|shortcut| {
                let ids = system.action_ids_with(&shortcut.stroke, bundled, edited);
                let actions = ids.into_iter().map(str::to_owned).collect::<Vec<_>>();
                (!actions.is_empty()).then(|| (shortcut.id.as_str(), Conflict { stroke: shortcut.stroke.clone(), actions }))
            })
            .collect();
        sort_as_hash_map(&mut conflicts, |(id, _)| id);
        conflicts.into_iter().map(|(_, conflict)| conflict).collect()
    }

    /// `calculateConflicts`: those of an action's shortcuts the system has too, and what it does
    /// with them.
    pub fn conflicts_of(&self, id: &str, system: &ActionSystem) -> Vec<(Shortcut, String)> {
        let shortcuts = system.keymap.shortcuts(id).iter();
        let description =
            |shortcut: &Shortcut| std::iter::once(&shortcut.first).chain(&shortcut.second).find_map(|stroke| self.description(stroke));
        shortcuts.filter_map(|shortcut| Some((shortcut.clone(), description(shortcut)?.to_owned()))).collect()
    }
}

/// An entry of `CopySymbolicHotKeys`'s array that is on: its key's code and its modifiers, which
/// are Carbon's, as `NSEvent`'s.
fn working_hot_key(entry: &Value) -> Option<(i64, i64)> {
    const MODIFIERS: [(i64, i64); 5] = [(1 << 8, COMMAND), (1 << 9, SHIFT), (1 << 11, OPTION), (1 << 12, CONTROL), (1 << 17, FUNCTION)];
    if entry["kHISymbolicHotKeyEnabled"].as_bool() != Some(true) {
        return None;
    }
    let carbon = entry["kHISymbolicHotKeyModifiers"].as_i64()?;
    let modifiers = MODIFIERS.iter().filter(|(flag, _)| carbon & flag != 0).fold(0, |all, (_, flag)| all | flag);
    Some((entry["kHISymbolicHotKeyCode"].as_i64()?, modifiers))
}

/// A setting's stroke. None without modifiers, for which Fn alone doesn't count, or for a key a
/// keymap has no name for.
fn stroke(character: i64, code: i64, modifiers: i64) -> Option<KeyStroke> {
    let has = |flag: i64| modifiers & flag != 0;
    let (ctrl, alt, shift, meta) = (has(CONTROL), has(OPTION), has(SHIFT), has(COMMAND));
    if !(ctrl || alt || shift || meta) {
        return None;
    }
    let key = match character {
        NO_CHARACTER => key_of_code(code)?.to_owned(),
        character => key_of_character(char::from_u32(character.try_into().ok()?)?)?,
    };
    Some(KeyStroke { ctrl, alt, shift, meta, key })
}

fn key_of_character(character: char) -> Option<String> {
    match character {
        ' ' => Some("space".to_owned()),
        character if character.is_control() => None,
        character => Some(character.to_lowercase().collect()),
    }
}

/// The key of a virtual key code (`kVK_…`), for those hot keys can have without a character.
fn key_of_code(code: i64) -> Option<&'static str> {
    Some(match code {
        18 => "1",
        19 => "2",
        20 => "3",
        21 => "4",
        23 => "5",
        22 => "6",
        26 => "7",
        28 => "8",
        25 => "9",
        29 => "0",
        36 => "enter",
        48 => "tab",
        49 => "space",
        51 => "backspace",
        53 => "escape",
        115 => "home",
        116 => "pageup",
        117 => "delete",
        119 => "end",
        121 => "pagedown",
        123 => "left",
        124 => "right",
        125 => "down",
        126 => "up",
        122 => "f1",
        120 => "f2",
        99 => "f3",
        118 => "f4",
        96 => "f5",
        97 => "f6",
        98 => "f7",
        100 => "f8",
        101 => "f9",
        109 => "f10",
        103 => "f11",
        111 => "f12",
        105 => "f13",
        107 => "f14",
        113 => "f15",
        106 => "f16",
        64 => "f17",
        79 => "f18",
        80 => "f19",
        _ => return None,
    })
}

/// A service's `key_equivalent`: `^` Control, `~` Option, `$` Shift, `@` Command, and the key.
fn key_equivalent(keys: &str) -> Option<KeyStroke> {
    let key = keys.chars().last()?;
    let modifiers = &keys[..keys.len() - key.len_utf8()];
    let has = |modifier: char| modifiers.contains(modifier);
    let shift = has('$') || key.is_uppercase();
    let stroke = KeyStroke { ctrl: has('^'), alt: has('~'), shift, meta: has('@'), key: key_of_character(key)? };
    (stroke.ctrl || stroke.alt || stroke.shift || stroke.meta).then_some(stroke)
}

/// `getDescription`: the name in "com.apple.Safari - Search With %WebSearchProvider@ - message".
fn service_name(key: &str) -> String {
    let name = key.split_once(" - ").and_then(|(_, rest)| rest.split_once(" - ")).map(|(name, _)| name);
    name.map_or_else(|| key.to_owned(), |name| name.replace(['%', '@'], ""))
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ptr::NonNull;

    use objc2_core_foundation::{
        CFArray, CFBoolean, CFDictionary, CFNumber, CFPreferencesAppSynchronize, CFPreferencesCopyAppValue, CFRetained, CFString, CFType,
    };
    use serde_json::Value;

    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C-unwind" {
        /// `CarbonEvents.h`: the system's hot keys, as an array of dictionaries the caller releases.
        fn CopySymbolicHotKeys(out: *mut Option<NonNull<CFArray>>) -> i32;
    }

    pub fn hot_keys() -> Value {
        setting("com.apple.symbolichotkeys", "AppleSymbolicHotKeys")
    }

    pub fn services() -> Value {
        setting("pbs", "NSServicesStatus")
    }

    pub fn working_hot_keys() -> Value {
        let mut array = None;
        // SAFETY: the function writes an array it has retained for the caller, or leaves none.
        let array = unsafe {
            CopySymbolicHotKeys(&mut array);
            array.map(|array| CFRetained::from_raw(array))
        };
        array.map_or(Value::Null, |array| to_json(&array))
    }

    fn setting(domain: &str, key: &str) -> Value {
        let domain = CFString::from_str(domain);
        // What the settings changed since they were last read.
        CFPreferencesAppSynchronize(&domain);
        CFPreferencesCopyAppValue(&CFString::from_str(key), &domain).map_or(Value::Null, |value| to_json(&value))
    }

    /// A property list as JSON; null for what JSON has no form for.
    fn to_json(value: &CFType) -> Value {
        if let Some(text) = value.downcast_ref::<CFString>() {
            text.to_string().into()
        } else if let Some(on) = value.downcast_ref::<CFBoolean>() {
            on.as_bool().into()
        } else if let Some(number) = value.downcast_ref::<CFNumber>() {
            number.as_i64().into()
        } else if let Some(array) = value.downcast_ref::<CFArray>() {
            // SAFETY: a property list's containers hold objects only.
            unsafe { array.cast_unchecked::<CFType>() }.iter().map(|item| to_json(&item)).collect()
        } else if let Some(dictionary) = value.downcast_ref::<CFDictionary>() {
            // SAFETY: as above, and its keys are strings.
            let (keys, values) = unsafe { dictionary.cast_unchecked::<CFString, CFType>() }.to_vecs();
            Value::Object(keys.iter().map(|key| key.to_string()).zip(values.iter().map(|value| to_json(value))).collect())
        } else {
            Value::Null
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jolt_actions::MAC_KEYMAP;
    use serde_json::json;

    /// `CopySymbolicHotKeys` with every hot key's own stroke on.
    fn all_working() -> Value {
        let carbon = |modifiers: i64| {
            [(1 << 8, COMMAND), (1 << 9, SHIFT), (1 << 11, OPTION), (1 << 12, CONTROL), (1 << 17, FUNCTION)]
                .iter()
                .filter(|(_, flag)| modifiers & flag != 0)
                .fold(0, |all, (flag, _)| all | flag)
        };
        let entry = |hot_key: &HotKey| {
            let (_, code, modifiers) = hot_key.default;
            json!({ "kHISymbolicHotKeyCode": code, "kHISymbolicHotKeyModifiers": carbon(modifiers), "kHISymbolicHotKeyEnabled": true })
        };
        HOT_KEYS.iter().map(entry).collect()
    }

    fn stroke_of(text: &str) -> KeyStroke {
        KeyStroke::parse(text).unwrap()
    }

    #[test]
    fn reads_the_settings() {
        let settings = json!({
            "64": { "enabled": false },
            "65": { "enabled": true, "value": { "type": "standard", "parameters": [102, 3, OPTION | COMMAND] } },
        });
        let mut working = all_working();
        working.as_array_mut().unwrap().push(json!({
            "kHISymbolicHotKeyCode": 3, "kHISymbolicHotKeyModifiers": 0x900, "kHISymbolicHotKeyEnabled": true,
        }));
        let shortcuts = SystemShortcuts::from_settings(&settings, &working, &Value::Null);
        assert_eq!(shortcuts.description(&stroke_of("meta SPACE")), None);
        assert_eq!(shortcuts.description(&stroke_of("alt meta F")), Some("Show Finder search window"));
        // Of those with one stroke, the last; the key with Fn as without.
        assert_eq!(shortcuts.description(&stroke_of("control UP")), Some("Windows: Tile Top Half"));
        // What this macOS doesn't have.
        let none = SystemShortcuts::from_settings(&settings, &Value::Null, &Value::Null);
        assert_eq!(none.description(&stroke_of("control UP")), None);
    }

    #[test]
    fn reads_the_services() {
        let services = json!({
            SERVICES[2].0: { "key_equivalent": "@$k" },
            SERVICES[3].0: { "enabled_services_menu": 0, "enabled_context_menu": 0 },
            "com.example.App - Do It - doIt": { "key_equivalent": "^D" },
            "com.example.App - Nothing - nothing": { "enabled_services_menu": 1 },
        });
        let shortcuts = SystemShortcuts::from_settings(&Value::Null, &Value::Null, &services);
        assert_eq!(shortcuts.description(&stroke_of("shift meta L")), None);
        assert_eq!(shortcuts.description(&stroke_of("shift meta K")), Some("Search With WebSearchProvider"));
        assert_eq!(shortcuts.description(&stroke_of("shift meta Y")), None);
        assert_eq!(shortcuts.description(&stroke_of("shift control D")), Some("Do It"));
        assert_eq!(shortcuts.description(&stroke_of("shift meta A")), Some("Search man Page Index in Terminal"));
    }

    #[test]
    fn finds_the_conflicts_in_the_references_order() {
        let shortcuts = SystemShortcuts::from_settings(&Value::Null, &all_working(), &Value::Null);
        let bundled = ActionSystem::load_bundled(MAC_KEYMAP);
        let conflicts = shortcuts.conflicts(&bundled, &bundled, &|_| false);
        let first: Vec<_> = conflicts.iter().map(|conflict| conflict.actions[0].as_str()).take(3).collect();
        assert_eq!(first, ["Generate", "PopupMenu-selectChild", "MethodUp"]);
        // The user's own comes first.
        let mut edited = bundled.clone();
        edited.set_shortcuts([(&"SaveAll".to_owned(), &vec![Shortcut::parse("control ENTER", None).unwrap()])]);
        let conflicts = shortcuts.conflicts(&edited, &bundled, &|id| id == "SaveAll");
        assert_eq!(conflicts[0].actions[..2], ["SaveAll", "Generate"]);
        let of = shortcuts.conflicts_of("Generate", &bundled);
        assert_eq!(of, [(Shortcut::parse("control ENTER", None).unwrap(), "Show contextual menu".to_owned())]);
    }
}
