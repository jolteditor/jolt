// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/terminal/emulator/src/com/intellij/terminal/emulator/impl/ghostty/OscCustomCommandSniffer.kt
// - plugins/terminal/frontend/src/com/intellij/terminal/frontend/session/TerminalShellIntegrationController.kt

//! The escape sequences of the shell integration (OSC 1341). The library ignores them.

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const PREFIX: &[u8] = b"\x1b]1341;";
/// `MAX_BUFFER_BYTES`
const LONGEST: usize = 1024 * 1024;

/// An event of the shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mark {
    /// The integration was loaded.
    Initialized {
        folder: Option<String>,
    },
    PromptStarted,
    PromptFinished,
    CommandStarted {
        command: Option<String>,
    },
    CommandFinished {
        exit_code: i32,
        folder: Option<String>,
    },
}

/// Finds marks in program output. Sequences can be split between calls.
#[derive(Debug, Default)]
pub struct Marks {
    /// How many bytes of `PREFIX` were matched.
    matched: usize,
    content: Vec<u8>,
    was_escape: bool,
}

impl Marks {
    /// Returns the end of the next mark, and the mark unless it is unknown.
    pub fn next(&mut self, output: &[u8]) -> Option<(usize, Option<Mark>)> {
        let mut at = 0;
        while at < output.len() {
            if self.matched == 0 && !self.was_escape {
                at += output[at..].iter().position(|byte| *byte == ESC)?;
            }
            let ended = self.take(output[at]);
            at += 1;
            if let Some(content) = ended {
                return Some((at, Mark::parse(&String::from_utf8_lossy(&content))));
            }
        }
        None
    }

    fn take(&mut self, byte: u8) -> Option<Vec<u8>> {
        let mut ended = None;
        if self.was_escape {
            if byte == b'\\' {
                ended = self.end();
            }
            self.reset();
            self.matched = 1;
        }
        if self.matched > 0 {
            if byte == BEL {
                ended = self.end();
            } else if self.matched == PREFIX.len() {
                if self.content.len() >= LONGEST {
                    self.reset();
                } else if byte != ESC {
                    self.content.push(byte);
                }
            } else if byte == PREFIX[self.matched] {
                self.matched += 1;
            } else {
                self.reset();
            }
        }
        self.was_escape = byte == ESC;
        ended
    }

    fn end(&mut self) -> Option<Vec<u8>> {
        let content = (self.matched == PREFIX.len()).then(|| std::mem::take(&mut self.content));
        self.reset();
        content
    }

    fn reset(&mut self) {
        self.matched = 0;
        self.content = Vec::new();
    }
}

impl Mark {
    fn parse(content: &str) -> Option<Self> {
        let mut parts = content.split(';');
        let name = parts.next()?;
        let value = |name: &str| parts.clone().find_map(|part| part.strip_prefix(name)?.strip_prefix('='));
        let folder = || value("current_directory").and_then(decoded).filter(|folder| !folder.is_empty());
        Some(match name {
            "initialized" => Self::Initialized { folder: folder() },
            "prompt_started" => Self::PromptStarted,
            "prompt_finished" => Self::PromptFinished,
            "command_started" => Self::CommandStarted { command: value("command").and_then(decoded) },
            "command_finished" => Self::CommandFinished { exit_code: value("exit_code")?.parse().ok()?, folder: folder() },
            _ => return None,
        })
    }
}

/// Hexadecimal digits, so that the text can't end the sequence.
fn decoded(digits: &str) -> Option<String> {
    let pairs = digits.as_bytes().chunks(2).map(|pair| u8::from_str_radix(str::from_utf8(pair).ok()?, 16).ok());
    String::from_utf8(pairs.collect::<Option<_>>()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The marks and the text up to the end of each.
    fn found(marks: &mut Marks, mut output: &[u8]) -> Vec<(usize, Option<Mark>)> {
        let mut found = Vec::new();
        while let Some((end, mark)) = marks.next(output) {
            found.push((end, mark));
            output = &output[end..];
        }
        found
    }

    #[test]
    fn marks_are_found_across_chunks() {
        let finished = Mark::CommandFinished { exit_code: 130, folder: Some("/tmp/ü".into()) };
        let text = b"\x1b[1ma\x1b]0;title\x07\x1b]1341;command_finished;exit_code=130;current_directory=2f746d702fc3bc\x1b\\rest";
        let end = text.len() - 4;
        assert_eq!(found(&mut Marks::default(), text), [(end, Some(finished.clone()))]);
        for split in 0..text.len() {
            let mut marks = Marks::default();
            let mut all = found(&mut marks, &text[..split]);
            all.extend(found(&mut marks, &text[split..]).into_iter().map(|(at, mark)| (split + at, mark)));
            assert_eq!(all, [(end, Some(finished.clone()))], "{split}");
        }
    }

    #[test]
    fn others_are_ignored() {
        let mut marks = Marks::default();
        assert_eq!(found(&mut marks, b"\x1b]1341;unknown\x07\x1b]134;prompt_started\x07"), [(15, None)]);
        assert_eq!(found(&mut marks, b"\x1b\x1b]1341;prompt_started\x07"), [(23, Some(Mark::PromptStarted))]);
        assert_eq!(found(&mut marks, b"\x1b]1341;command_finished;exit_code=x\x07"), [(36, None)]);
        // An interrupted sequence.
        assert_eq!(found(&mut marks, b"\x1b]1341;prompt_\x1b[0mstarted\x07"), []);
    }
}
