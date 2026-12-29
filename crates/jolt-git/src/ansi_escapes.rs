// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-util-io/src/com/intellij/execution/process/AnsiEscapeDecoder.java
// - platform/platform-util-io/src/com/intellij/execution/process/AnsiStreamingLexer.java
// - platform/platform-util-io/src/com/intellij/execution/process/AnsiTerminalEmulator.java

//! The codes that color text in a terminal, taken out of what a program writes.

const ESCAPE: char = '\u{1b}';

/// One of the attributes that text has besides its colors.
#[derive(Clone, Copy)]
enum Attribute {
    Font,
    Weight,
    Italic,
    Fraktur,
    Underline,
    Blink,
    Inverse,
    Concealed,
    CrossedOut,
    Frame,
    Overlined,
}

#[derive(Clone, Copy, PartialEq)]
enum Color {
    /// One of the 16 that the color scheme has.
    Named(u8),
    Other,
}

/// How a terminal would show what comes next.
#[derive(Default, PartialEq)]
struct State {
    /// By [`Attribute`], zero for none.
    attributes: [u32; 11],
    foreground: Option<Color>,
    background: Option<Color>,
}

impl State {
    /// `AnsiTerminalEmulator.processSgr`.
    fn follow(&mut self, codes: &str) {
        let separator = if codes.contains(':') { ':' } else { ';' };
        let mut codes = codes.split(separator).map_while(|code| if code.is_empty() { Some(0) } else { code.parse().ok() });
        while let Some(code) = codes.next() {
            use Attribute::*;
            let changes: &[(Attribute, u32)] = match code {
                0 => {
                    *self = Self::default();
                    continue;
                }
                1 | 2 => &[(Weight, code)],
                3 => &[(Italic, 1)],
                4 => &[(Underline, 1)],
                5 | 6 => &[(Blink, code)],
                7 => &[(Inverse, 1)],
                8 => &[(Concealed, 1)],
                9 => &[(CrossedOut, 1)],
                10..=19 => &[(Font, code - 10)],
                20 => &[(Fraktur, 1)],
                21 => &[(Weight, 0), (Underline, 2)],
                22 => &[(Weight, 0)],
                23 => &[(Italic, 0), (Fraktur, 0)],
                24 => &[(Underline, 0)],
                25 => &[(Blink, 0)],
                27 => &[(Inverse, 0)],
                28 => &[(Concealed, 0)],
                29 => &[(CrossedOut, 0)],
                51 | 52 => &[(Frame, code)],
                53 => &[(Overlined, 1)],
                54 => &[(Frame, 0)],
                55 => &[(Overlined, 0)],
                _ => {
                    match code {
                        30..=37 => self.foreground = Some(Color::Named((code - 30) as u8)),
                        38 => self.foreground = encoded(&mut codes),
                        39 => self.foreground = None,
                        40..=47 => self.background = Some(Color::Named((code - 40) as u8)),
                        48 => self.background = encoded(&mut codes),
                        49 => self.background = None,
                        90..=97 => self.foreground = Some(Color::Named((code - 82) as u8)),
                        100..=107 => self.background = Some(Color::Named((code - 92) as u8)),
                        _ => {}
                    }
                    continue;
                }
            };
            changes.iter().for_each(|(attribute, value)| self.attributes[*attribute as usize] = *value);
        }
    }

    fn color(&self) -> TerminalColor {
        match self.foreground {
            Some(Color::Named(index)) => TerminalColor::Named(index),
            _ if *self == Self::default() => TerminalColor::None,
            _ => TerminalColor::Default,
        }
    }
}

/// `decodeColor`: one of 256, or its red, green and blue.
fn encoded(codes: &mut impl Iterator<Item = u32>) -> Option<Color> {
    match codes.next()? {
        5 => codes.next().map(|index| u8::try_from(index).ok().filter(|index| *index < 16).map_or(Color::Other, Color::Named)),
        2 => codes.by_ref().take(3).last().map(|_| Color::Other),
        _ => None,
    }
}

/// The color of some text in a terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalColor {
    /// The text has no codes.
    None,
    /// That of ordinary text: other things about it differ.
    Default,
    /// One of 16: black, red, green, yellow, blue, magenta, cyan and light gray, then the same, brighter.
    Named(u8),
}

/// Reads one of a program's outputs.
#[derive(Default)]
pub struct AnsiDecoder {
    state: State,
    /// A code that has yet to end.
    begun: String,
}

impl AnsiDecoder {
    /// The next text without its codes, in parts of one color each.
    pub fn decode(&mut self, text: &str) -> Vec<(TerminalColor, String)> {
        let text = std::mem::take(&mut self.begun) + text;
        let (mut parts, mut rest) = (Vec::new(), text.as_str());
        while !rest.is_empty() {
            if let Some(after) = rest.strip_prefix(ESCAPE) {
                let Some(first) = after.chars().next() else { break };
                if matches!(first, '=' | '>') {
                    rest = &after[1..];
                    continue;
                }
                if first == '[' {
                    let codes = &after[1..];
                    let inner = codes.trim_start_matches(|c| ('0'..='?').contains(&c)).trim_start_matches(|c| (' '..='/').contains(&c));
                    let Some(last) = inner.chars().next() else { break };
                    if ('@'..='~').contains(&last) {
                        if last == 'm' {
                            self.state.follow(&codes[..codes.len() - inner.len()]);
                        }
                        rest = &inner[1..];
                        continue;
                    }
                }
            }
            // Up to the next one; an escape that starts none of these is text.
            let start = rest.chars().next().map_or(0, char::len_utf8);
            let end = rest[start..].find(ESCAPE).map_or(rest.len(), |at| start + at);
            parts.push((self.state.color(), rest[..end].to_owned()));
            rest = &rest[end..];
        }
        self.begun = rest.to_owned();
        parts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_last_until_they_change() {
        let mut decoder = AnsiDecoder::default();
        let mut decode = |text: &str| decoder.decode(text);
        use TerminalColor::{Default, Named, None};
        let part = |color, text: &str| (color, text.to_owned());
        assert_eq!(decode("plain \u{1b}[31;1mred"), [part(None, "plain "), part(Named(1), "red")]);
        assert_eq!(decode("still\u{1b}[39m bold\u{1b}[m."), [part(Named(1), "still"), part(Default, " bold"), part(None, ".")]);
        assert_eq!(
            decode("\u{1b}[92mgreen\u{1b}[0;38;5;3my\u{1b}[38;5;200mx"),
            [part(Named(10), "green"), part(Named(3), "y"), part(Default, "x")]
        );
        assert_eq!(decode("\u{1b}[38;2;1;2;31ma\u{1b}[49;0mb"), [part(Default, "a"), part(None, "b")]);
    }

    #[test]
    fn other_codes_are_left_out() {
        let mut decoder = AnsiDecoder::default();
        let texts = |parts: Vec<(TerminalColor, String)>| parts.into_iter().map(|(_, text)| text).collect::<Vec<_>>();
        assert_eq!(texts(decoder.decode("a\u{1b}[Kb\u{1b}=c")), ["a", "b", "c"]);
        // One that goes on in the next text.
        assert_eq!(texts(decoder.decode("a\u{1b}[3")), ["a"]);
        assert_eq!(decoder.decode("2mb"), [(TerminalColor::Named(2), "b".into())]);
        // No code at all.
        assert_eq!(texts(decoder.decode("\u{1b}(B\u{e9}\u{1b}[\u{e9}")), ["\u{1b}(B\u{e9}", "\u{1b}[\u{e9}"]);
    }
}
