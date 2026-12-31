// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/terminal/emulator/src/com/intellij/terminal/emulator/TerminalInputModifier.kt
// - plugins/terminal/emulator/src/com/intellij/terminal/emulator/TerminalKeyEvents.kt
// - plugins/terminal/emulator/src/com/intellij/terminal/emulator/TerminalMouseEvents.kt
// - plugins/terminal/emulator/src/com/intellij/terminal/emulator/TerminalMouseModes.kt

//! Key and mouse events. `jolt-emulator` encodes them as input for the program.

use std::ops::BitOr;

macro_rules! keys {
    ($($key:ident),* $(,)?) => {
        /// A physical key, independent of the keyboard layout. The names are the W3C's `code` values
        /// (<https://www.w3.org/TR/uievents-code>), and the values are those of `GhosttyKey`.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[repr(i32)]
        pub enum Key { $($key),* }

        impl Key {
            pub const ALL: &[Self] = &[$(Self::$key),*];

            /// The W3C's name, such as `KeyA` or `ArrowUp`.
            pub fn name(self) -> String {
                let name = format!("{self:?}");
                if name.len() == 1 { format!("Key{name}") } else { name }
            }

            /// `Unidentified` for unknown names.
            pub fn named(name: &str) -> Self {
                let name = name.strip_prefix("Key").filter(|letter| letter.len() == 1).unwrap_or(name);
                match name {
                    $(stringify!($key) => Self::$key,)*
                    _ => Self::Unidentified,
                }
            }
        }
    };
}

keys! {
    Unidentified, Backquote, Backslash, BracketLeft, BracketRight, Comma, Digit0, Digit1, Digit2, Digit3, Digit4, Digit5,
    Digit6, Digit7, Digit8, Digit9, Equal, IntlBackslash, IntlRo, IntlYen, A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P,
    Q, R, S, T, U, V, W, X, Y, Z, Minus, Period, Quote, Semicolon, Slash, AltLeft, AltRight, Backspace, CapsLock,
    ContextMenu, ControlLeft, ControlRight, Enter, MetaLeft, MetaRight, ShiftLeft, ShiftRight, Space, Tab, Convert,
    KanaMode, NonConvert, Delete, End, Help, Home, Insert, PageDown, PageUp, ArrowDown, ArrowLeft, ArrowRight, ArrowUp,
    NumLock, Numpad0, Numpad1, Numpad2, Numpad3, Numpad4, Numpad5, Numpad6, Numpad7, Numpad8, Numpad9, NumpadAdd,
    NumpadBackspace, NumpadClear, NumpadClearEntry, NumpadComma, NumpadDecimal, NumpadDivide, NumpadEnter, NumpadEqual,
    NumpadMemoryAdd, NumpadMemoryClear, NumpadMemoryRecall, NumpadMemoryStore, NumpadMemorySubtract, NumpadMultiply,
    NumpadParenLeft, NumpadParenRight, NumpadSubtract, NumpadSeparator, NumpadUp, NumpadDown, NumpadRight, NumpadLeft,
    NumpadBegin, NumpadHome, NumpadEnd, NumpadInsert, NumpadDelete, NumpadPageUp, NumpadPageDown, Escape, F1, F2, F3, F4,
    F5, F6, F7, F8, F9, F10, F11, F12, F13, F14, F15, F16, F17, F18, F19, F20, F21, F22, F23, F24, F25, Fn, FnLock,
    PrintScreen, ScrollLock, Pause, BrowserBack, BrowserFavorites, BrowserForward, BrowserHome, BrowserRefresh,
    BrowserSearch, BrowserStop, Eject, LaunchApp1, LaunchApp2, LaunchMail, MediaPlayPause, MediaSelect, MediaStop,
    MediaTrackNext, MediaTrackPrevious, Power, Sleep, AudioVolumeDown, AudioVolumeMute, AudioVolumeUp, WakeUp, Copy, Cut,
    Paste,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(i32)]
pub enum KeyAction {
    /// Only reported to programs that enable the Kitty keyboard protocol.
    Release = 0,
    #[default]
    Press = 1,
    Repeat = 2,
}

/// Held modifier keys and active locks, as in `GhosttyMods`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers(u16);

impl Modifiers {
    pub const NONE: Self = Self(0);
    pub const SHIFT: Self = Self(1);
    pub const CONTROL: Self = Self(1 << 1);
    pub const ALT: Self = Self(1 << 2);
    pub const SUPER: Self = Self(1 << 3);
    pub const CAPS_LOCK: Self = Self(1 << 4);
    pub const NUM_LOCK: Self = Self(1 << 5);

    pub fn bits(self) -> u16 {
        self.0
    }

    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    /// Unknown bits are ignored.
    pub fn from_bits(bits: u16) -> Self {
        Self(bits & 0b11_1111)
    }
}

impl BitOr for Modifiers {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: Key,
    pub action: KeyAction,
    pub modifiers: Modifiers,
    /// Modifiers used by the keyboard layout to produce `text`, such as Shift in Shift+2 for "@".
    pub consumed: Modifiers,
    /// The text produced in the current keyboard layout. Empty for keys such as arrows and for Ctrl+letter.
    pub text: String,
    /// The character produced without modifiers.
    pub unshifted: Option<char>,
    /// Alt was used to type `text`, as with the Option key of macOS. Otherwise Alt adds an escape prefix.
    pub alt_types: bool,
    /// An input method is composing text. Such events are not sent to the program.
    pub is_composing: bool,
}

impl KeyEvent {
    pub fn new(key: Key, modifiers: Modifiers) -> Self {
        Self {
            key,
            action: KeyAction::Press,
            modifiers,
            consumed: Modifiers::NONE,
            text: String::new(),
            unshifted: None,
            alt_types: false,
            is_composing: false,
        }
    }

    pub fn typed(key: Key, text: &str) -> Self {
        Self { text: text.into(), unshifted: text.chars().next(), ..Self::new(key, Modifiers::NONE) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum MouseAction {
    Press = 0,
    Release = 1,
    Motion = 2,
}

/// A wheel step is a press of `WheelUp` or `WheelDown`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum MouseButton {
    Left = 1,
    Right = 2,
    Middle = 3,
    WheelUp = 4,
    WheelDown = 5,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MouseEvent {
    pub action: MouseAction,
    /// The pressed or held button.
    pub button: Option<MouseButton>,
    pub column: u16,
    pub row: u16,
    pub modifiers: Modifiers,
}

/// Mouse events requested by the program. Unless `None`, clicks go to the program and don't select text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MouseTracking {
    #[default]
    None,
    /// Button presses (mode 9).
    Presses,
    /// Button presses and releases (mode 1000).
    Buttons,
    /// Buttons, and motion while a button is held (mode 1002).
    Drags,
    /// Buttons and all motion (mode 1003).
    Motion,
}
