// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/util/src/com/intellij/BundleBase.kt
// - platform/platform-api/src/com/intellij/openapi/ui/DialogWrapper.java
// - platform/platform-api/src/com/intellij/util/ui/DialogUtil.java

//! Mnemonics in bundle texts: `&Cancel`, `_Yes`, `&&Open` (a mnemonic that macOS keeps). A text
//! goes through `replaceMnemonicAmpersand` into an action's name, `extractMnemonic` into its
//! button's text, and `DialogUtil.setTextWithMnemonic` (once the button is in a window,
//! `MnemonicHelper`) into the text the button shows.

use gpui::{Pixels, SharedString, Window};

/// `BundleBase.MNEMONIC`: the character the mnemonic's letter follows.
pub const MNEMONIC: char = '\u{1B}';

/// `BundleBase.replaceMnemonicAmpersand`: the `&` before the mnemonic's letter becomes
/// [`MNEMONIC`] (on macOS only `&&` does, if the text has one), `\&` a plain `&`.
pub fn replace_mnemonic_ampersand(value: &str) -> String {
    replace_ampersand(value, cfg!(target_os = "macos"))
}

fn replace_ampersand(value: &str, mac: bool) -> String {
    if !value.contains('&') || value.contains(MNEMONIC) {
        return value.to_owned();
    }
    let chars: Vec<char> = value.chars().collect();
    let mac_mnemonic = value.contains("&&");
    let mut builder = String::new();
    let mut mnemonic_added = false;
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '\\' if chars.get(i + 1) == Some(&'&') => {
                builder.push('&');
                i += 1;
            }
            '&' if chars.get(i + 1) == Some(&'&') => {
                if mac && !mnemonic_added {
                    mnemonic_added = true;
                    builder.push(MNEMONIC);
                }
                i += 1;
            }
            '&' => {
                if (!mac || !mac_mnemonic) && !mnemonic_added {
                    mnemonic_added = true;
                    builder.push(MNEMONIC);
                }
            }
            c => builder.push(c),
        }
        i += 1;
    }
    builder
}

/// `DialogWrapper.extractMnemonic`'s text: each `_` or `&` dropped, the character after it kept
/// (a doubled one once). [`MNEMONIC`] is left in.
pub fn extract_mnemonic(text: &str) -> String {
    let mut plain = String::new();
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == '_' || ch == '&' {
            match chars.next() {
                Some(next) => plain.push(next),
                None => break,
            }
        } else {
            plain.push(ch);
        }
    }
    plain
}

/// `DialogUtil.setTextWithMnemonic` with [`MNEMONIC`]: the text without the marker, if it has one
/// with a character after it.
pub fn without_marker(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let marked = chars.iter().enumerate().any(|(i, &ch)| ch == MNEMONIC && i + 1 < chars.len());
    if !marked {
        return text.to_owned();
    }
    chars.into_iter().filter(|&ch| ch != MNEMONIC).collect()
}

/// A dialog button's text from its option (`DialogWrapper.createJButtonForAction` after
/// `replaceMnemonicAmpersand`): what it is measured with when its size is taken, the marker in.
pub fn dialog_button_text(option: &str) -> String {
    extract_mnemonic(&replace_mnemonic_ampersand(option))
}

/// The text the dialog button shows once `MnemonicHelper` has taken its marker out.
pub fn dialog_button_label(option: &str) -> String {
    without_marker(&dialog_button_text(option))
}

/// The mnemonic of a menu's text (`TextWithMnemonic`): the text, and which of its characters it is. An item whose owner
/// gives it another text has none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mnemonic {
    text: SharedString,
    index: usize,
}

impl Mnemonic {
    pub fn new(text: impl Into<SharedString>, index: usize) -> Self {
        Self { text: text.into(), index }
    }

    /// The character's place in `text`, if the mnemonic is of that text.
    pub fn index_in(&self, text: &str) -> Option<usize> {
        (self.text.as_ref() == text).then_some(self.index)
    }

    /// Its letter, in lower case.
    pub fn letter(&self) -> Option<char> {
        self.text.chars().nth(self.index)?.to_lowercase().next()
    }
}

/// Where the line under the character at `index` starts and how wide it is
/// (`BasicGraphicsUtils.drawStringUnderlineCharAt`, which puts it a pixel under the baseline).
pub fn underline(text: &str, index: usize, font: &gpui::Font, size: Pixels, window: &Window) -> Option<(f32, f32)> {
    let before: String = text.chars().take(index).collect();
    let letter = text.chars().nth(index)?.to_string();
    let width = |text: &str| f32::from(crate::text_metrics::java_string_width(text, font, size, window));
    Some((width(&before), width(&letter)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_the_mnemonic() {
        for mac in [false, true] {
            assert_eq!(replace_ampersand("&Cancel", mac), "\u{1B}Cancel");
            assert_eq!(replace_ampersand("Rebase onto Remote", mac), "Rebase onto Remote");
            assert_eq!(replace_ampersand("Save \\& Close", mac), "Save & Close");
        }
        // `&&` is dropped where it isn't the mnemonic, the spaces around it kept.
        assert_eq!(replace_ampersand("&Open && Close", false), "\u{1B}Open  Close");
        assert_eq!(replace_ampersand("&Open && Close", true), "Open \u{1B} Close");
    }

    #[test]
    fn button_text_keeps_the_marker() {
        assert_eq!(extract_mnemonic("_Yes"), "Yes");
        assert_eq!(extract_mnemonic("a__b"), "a_b");
        assert_eq!(dialog_button_text("&Cancel"), "\u{1B}Cancel");
        assert_eq!(dialog_button_label("&Cancel"), "Cancel");
        assert_eq!(dialog_button_text("_Yes"), "Yes");
        assert_eq!(dialog_button_label("Cancel"), "Cancel");
    }
}
