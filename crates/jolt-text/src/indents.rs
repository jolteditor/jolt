// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/code-style-api/src/com/intellij/psi/codeStyle/CodeStyleSettings.java.

//! How the lines of a text are indented.

use jolt_syntax::Typing;

use crate::document::{Document, TAB_SIZE};

/// Lines looked at to find the indentation in use.
const SAMPLED_LINES: usize = 1000;

/// The columns of a level and whether it is a tab: as asked for the file, else as most of the text has it, else the
/// language's (`CodeStyleSettings.getIndentOptionsByFile`).
pub fn indent_style(document: &Document, typing: Option<Typing>) -> (usize, bool) {
    let asked = document.code_style();
    let own = (typing.map_or(TAB_SIZE, |typing| typing.indent), typing.is_some_and(|typing| typing.tabs));
    let known = asked.tabs.is_some() && (asked.indent_size.is_some() || asked.tabs == Some(true));
    let (size, tabs) = if known || !asked.detects_indents { own } else { found_indents(document, own) };
    let tabs = asked.tabs.unwrap_or(tabs);
    (asked.indent_size.unwrap_or(if tabs { document.tab_size() } else { size }), tabs)
}

/// What most of the text has (in place of `DetectableIndentOptionsProvider`), else what is given.
pub fn found_indents(document: &Document, (default, default_tabs): (usize, bool)) -> (usize, bool) {
    let (mut tabs, mut spaces, mut steps) = (0, 0, [0; 9]);
    let mut before = 0;
    for line in document.rope().lines().take(SAMPLED_LINES) {
        let width = line.chars().take_while(|c| *c == ' ').count();
        match line.get_char(width) {
            None | Some('\n' | '\r') => continue,
            Some('\t') if width == 0 => tabs += 1,
            // A comment's asterisks stand one column in.
            Some('*') => continue,
            _ if width > 0 => {
                spaces += 1;
                if width > before && width - before < steps.len() {
                    steps[width - before] += 1;
                }
            }
            _ => {}
        }
        before = width;
    }
    // One long step is a continuation rather than a level.
    let most =
        (2..steps.len()).max_by_key(|step| (steps[*step], *step == default)).filter(|step| steps[*step] > usize::from(*step > default));
    let uses_tabs = if tabs == spaces { default_tabs } else { tabs > spaces };
    (most.unwrap_or(default), uses_tabs)
}
