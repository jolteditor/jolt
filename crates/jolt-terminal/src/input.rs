// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/terminal/emulator/src/com/intellij/terminal/emulator/TerminalInputModifier.kt
// - plugins/terminal/emulator/src/com/intellij/terminal/emulator/TerminalKeyEvents.kt
// - plugins/terminal/emulator/src/com/intellij/terminal/emulator/TerminalMouseEvents.kt
// - plugins/terminal/emulator/src/com/intellij/terminal/emulator/TerminalMouseModes.kt

//! What the user does in a terminal, for [`crate::Emulator`] to turn into what the program reads.

use std::ops::BitOr;

macro_rules! keys {
    ($($key:ident),* $(,)?) => {
        /// A key by its place on the keyboard, as in the W3C's `code` values (<https://www.w3.org/TR/uievents-code>). What it types in
        /// the user's layout is in [`KeyEvent::text`]. The numbers are the library's.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[repr(i32)]
        pub enum Key { $($key),* }

        impl Key {
            pub const ALL: &[Self] = &[$(Self::$key),*];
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
    /// Only programs that ask for it get to know (Kitty's keyboard protocol).
    Release = 0,
    #[default]
    Press = 1,
    Repeat = 2,
}

/// The keys held down, and the locks.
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

    /// Those that this version knows.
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
    /// Those that the layout has used for the text, as Shift for the "@" of Shift+2.
    pub consumed: Modifiers,
    /// What the key types in the user's layout. Nothing for arrows, or for Ctrl with a letter.
    pub text: String,
    /// What it types without modifiers.
    pub unshifted: Option<char>,
    /// Whether an input method is in the middle of something. The program then gets nothing.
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

/// The wheel is two buttons. Each step is a press.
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
    /// The one that is pressed or held.
    pub button: Option<MouseButton>,
    pub column: u16,
    pub row: u16,
    pub modifiers: Modifiers,
}

/// What a program wants to know about the mouse. With anything but `None`, clicks are the program's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MouseTracking {
    #[default]
    None,
    /// Presses (mode 9).
    Presses,
    /// Presses and releases (mode 1000).
    Buttons,
    /// Also the motion while a button is held (mode 1002).
    Drags,
    /// All motion (mode 1003).
    Motion,
}
