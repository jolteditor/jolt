// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/code-style-api/src/com/intellij/psi/codeStyle/CodeStyleSettings.java (what a file's options are)
// - platform/code-style-api/src/com/intellij/psi/codeStyle/modifier/TransientCodeStyleSettings.java

//! How a file's text is to be written, as far as something else than its language and the text itself says so.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use crate::charset::Charset;
use crate::document::Endings;

/// What is asked for a file; whatever is none is as its language, its text or the settings have it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeStyle {
    /// The columns of a level (`INDENT_SIZE`).
    pub indent_size: Option<usize>,
    /// Whether levels are tabs (`USE_TAB_CHARACTER`).
    pub tabs: Option<bool>,
    /// The columns of a tab (`TAB_SIZE`).
    pub tab_size: Option<usize>,
    /// How many columns what goes on in the next line is further in (`CONTINUATION_INDENT_SIZE`).
    pub continuation: Option<usize>,
    /// Whether the text's own indentation counts where nothing else is asked for (`AUTODETECT_INDENTS`).
    pub detects_indents: bool,
    /// `RIGHT_MARGIN`.
    pub right_margin: Option<usize>,
    /// The line breaks of a text that has none yet (`LINE_SEPARATOR`).
    pub endings: Option<Endings>,
    /// The encoding of a new file, and whether it starts with a byte order mark.
    pub charset: Option<(Charset, bool)>,
    /// Whether saving strips the trailing spaces of all lines, or of none (`TrailingSpacesOptionsProvider`).
    pub strips_spaces: Option<bool>,
    /// Whether saving puts a line break at the end, or doesn't.
    pub ensures_line_break: Option<bool>,
}

impl Default for CodeStyle {
    fn default() -> Self {
        Self {
            indent_size: None,
            tabs: None,
            tab_size: None,
            continuation: None,
            detects_indents: true,
            right_margin: None,
            endings: None,
            charset: None,
            strips_spaces: None,
            ensures_line_break: None,
        }
    }
}

type Source = fn(&Path) -> Arc<CodeStyle>;

static SOURCE: OnceLock<Source> = OnceLock::new();

/// Has `source` tell what is asked for each file; the first one stays.
pub fn set_source(source: Source) {
    SOURCE.set(source).ok();
}

/// What is asked for the file at `path`, if it is the path of a file at all.
pub fn of(path: &Path) -> Arc<CodeStyle> {
    SOURCE.get().filter(|_| path.is_absolute()).map(|source| source(path)).unwrap_or_default()
}

/// Set when the source may tell something else: open editors ask again (`CodeStyleSettingsListener`).
#[derive(Default)]
pub struct CodeStylesChanged;

impl gpui::Global for CodeStylesChanged {}
