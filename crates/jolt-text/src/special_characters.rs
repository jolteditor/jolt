// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/openapi/editor/impl/view/SpecialCharacterFragment.java.

//! The names of characters that can't be seen, such as control codes and spaces of other widths.

/// About how many columns' room a character other than a tab takes.
pub fn columns(character: char) -> usize {
    code(character).map_or(1, str::len)
}

/// `SPECIAL_CHAR_CODES`.
pub fn code(character: char) -> Option<&'static str> {
    const CONTROLS: [&str; 32] = [
        "NUL", "SOH", "STX", "ETX", "EOT", "ENQ", "ACK", "BEL", "BS", "", "", "VT", "FF", "", "SO", "SI", "DLE", "DC1", "DC2", "DC3",
        "DC4", "NAK", "SYN", "ETB", "CAN", "EM", "SUB", "ESC", "FS", "GS", "RS", "US",
    ];
    /// From U+0080 on.
    const MORE_CONTROLS: [&str; 32] = [
        "", "HOP", "BPH", "NBH", "IND", "NEL", "SSA", "ESA", "HTS", "HTJ", "VTS", "PLD", "PLU", "RI", "SS2", "SS3", "DCS", "PU1", "PU2",
        "STS", "CCH", "MW", "SPA", "EPA", "SOS", "SGCI", "SCI", "CSI", "ST", "OSC", "PM", "APC",
    ];
    /// From U+2000 on.
    const SPACES: [&str; 16] =
        ["NQSP", "MQSP", "ENSP", "EMSP", "3/MSP", "4/MSP", "6/MSP", "FSP", "PSP", "THSP", "HSP", "ZWSP", "ZWNJ", "ZWJ", "LRM", "RLM"];
    /// From U+2028 on.
    const SEPARATORS: [&str; 8] = ["LSEP", "PSEP", "LRE", "RLE", "PDF", "LRO", "RLO", "NNBSP"];
    /// From U+2060 on.
    const INVISIBLE: [&str; 16] =
        ["WJ", "f()", "x", ",", "+", "", "LRI", "RLI", "FSI", "PDI", "ISS", "ASS", "IAFS", "AAFS", "NADS", "NODS"];
    let at = |codes: &[&'static str], first: char| codes[character as usize - first as usize];
    let code = match character {
        ' '..='~' => "",
        '\0'..='\u{1f}' => at(&CONTROLS, '\0'),
        '\u{7f}' => "DEL",
        '\u{80}'..='\u{9f}' => at(&MORE_CONTROLS, '\u{80}'),
        '\u{a0}' => "NBSP",
        '\u{ad}' => "SHY",
        '\u{34f}' => "CGJ",
        '\u{61c}' => "ALM",
        '\u{2000}'..='\u{200f}' => at(&SPACES, '\u{2000}'),
        '\u{2028}'..='\u{202f}' => at(&SEPARATORS, '\u{2028}'),
        '\u{205f}' => "MMSP",
        '\u{2060}'..='\u{206f}' => at(&INVISIBLE, '\u{2060}'),
        '\u{feff}' => "ZWNBSP",
        _ => "",
    };
    (!code.is_empty()).then_some(code)
}
