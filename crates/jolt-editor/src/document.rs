// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/util-rt/src/com/intellij/openapi/util/io/FileUtilRt.java (file size limits)
// - platform/core-impl/src/com/intellij/openapi/fileEditor/impl/LoadTextUtil.java

//! Documents: file text in a rope, so editing and line lookup stay cheap however large the file.

use std::path::Path;
use std::sync::Arc;

use jolt_syntax::{Language, Span, Syntax};
use ropey::Rope;

use crate::code_style::CodeStyle;
use crate::line_columns::LineColumns;
use crate::live_templates::Piece;

/// Above this size language features are off and the file is not sent to language servers
/// (`FileUtilRt.DEFAULT_INTELLISENSE_LIMIT`).
pub const INTELLISENSE_LIMIT: u64 = 2500 * 1024;

/// Above this size the file is not loaded as a document (`FileUtilRt.LARGE_FOR_CONTENT_LOADING`).
/// Such files will open in a read-only, paged viewer.
pub const CONTENT_LOAD_LIMIT: u64 = 20 * 1024 * 1024;

#[derive(Clone)]
pub struct Document {
    rope: Rope,
    pub format: FileFormat,
    /// Whether the file is small enough for language features.
    pub language_features: bool,
    /// The syntax tree, for a text in a known language (`set_language`).
    syntax: Option<Syntax>,
    /// The name of the file it was given (`set_language`).
    path: Option<Arc<Path>>,
    /// Whether it is a live template's text, whose variables no language knows.
    is_template: bool,
    /// What is asked for that file.
    style: Arc<CodeStyle>,
    indents: LineColumns,
    lengths: LineColumns,
}

impl Document {
    pub fn from_text(text: &str) -> Self {
        let size = text.len() as u64;
        Self {
            format: FileFormat::default(),
            rope: Rope::from_str(text),
            language_features: size <= INTELLISENSE_LIMIT,
            syntax: None,
            path: None,
            is_template: false,
            style: Arc::default(),
            indents: LineColumns::indents(),
            lengths: LineColumns::lengths(),
        }
    }

    /// A live template's text, in the language of that name (`TemplateEditorUtil.setHighlighter`).
    pub fn of_template(text: &str, language: Option<&str>) -> Self {
        let syntax = language.and_then(Language::named).map(Syntax::new);
        Self { is_template: true, syntax, ..Self::from_text(text) }
    }

    /// Reads a template's text as another language's.
    pub(crate) fn set_template_language(&mut self, language: Option<&str>) {
        self.syntax = language.and_then(Language::named).map(Syntax::new);
    }

    pub(crate) fn is_template(&self) -> bool {
        self.is_template
    }

    /// The text as its language is to see it: a template's variables are names.
    fn code(&self) -> Rope {
        let mut code = self.rope.clone();
        if self.is_template {
            for variable in variable_ranges(&self.rope) {
                for at in [variable.start, variable.end - 1] {
                    code.remove(at..at + 1);
                    code.insert_char(at, '_');
                }
            }
        }
        code
    }

    pub fn line_count(&self) -> usize {
        // A final line break starts an empty last line, which IntelliJ numbers too.
        self.rope.len_lines()
    }

    /// The number of characters in line `index`, without its line break.
    pub fn line_len(&self, index: usize) -> usize {
        let line = self.rope.line(index);
        let mut len = line.len_chars();
        while len > 0 && matches!(line.char(len - 1), '\n' | '\r') {
            len -= 1;
        }
        len
    }

    /// Characters `start..end` of line `index` (clamped to the line, without its line break).
    pub fn line_slice(&self, index: usize, start: usize, end: usize) -> String {
        let len = self.line_len(index);
        let end = end.min(len);
        let start = start.min(end);
        self.rope.line(index).slice(start..end).chars().collect()
    }

    /// The character index of `column` in `line`.
    pub fn char_index(&self, line: usize, column: usize) -> usize {
        // Finding a line's length takes time, and most ask for its start.
        let within = if column == 0 { 0 } else { column.min(self.line_len(line)) };
        self.rope.line_to_char(line) + within
    }

    pub fn rope(&self) -> &Rope {
        &self.rope
    }

    /// The column where the character at `column` of a line shows, tabs being wider than others.
    pub(crate) fn visual_column(&self, line: usize, column: usize) -> usize {
        crate::line_actions::visual_column(&self.line_slice(line, 0, column), self.tab_size())
    }

    /// The text between two character indexes.
    pub fn text(&self, start: usize, end: usize) -> String {
        let end = end.min(self.rope.len_chars());
        self.rope.slice(start.min(end)..end).into()
    }

    /// The character at `column` of `line`, if it is not past the end.
    pub fn char_at(&self, line: usize, column: usize) -> Option<char> {
        (column < self.line_len(line)).then(|| self.rope.line(line).char(column))
    }

    pub fn same_text(&self, other: &Self) -> bool {
        self.rope == other.rope
    }

    /// The whole text.
    pub fn contents(&self) -> String {
        self.rope.to_string()
    }

    /// The character index of a byte offset.
    pub fn char_to_byte(&self, char_index: usize) -> usize {
        self.rope.char_to_byte(char_index.min(self.rope.len_chars()))
    }

    pub fn byte_to_char(&self, byte: usize) -> usize {
        self.rope.byte_to_char(byte.min(self.rope.len_bytes()))
    }

    /// The number of characters.
    pub fn len_chars(&self) -> usize {
        self.rope.len_chars()
    }

    /// The (line, column) of a character index.
    pub fn position_of(&self, char_index: usize) -> (usize, usize) {
        let char_index = char_index.min(self.rope.len_chars());
        let line = self.rope.char_to_line(char_index);
        (line, char_index - self.rope.line_to_char(line))
    }

    /// The UTF-16 offset of a character index, for text input.
    pub fn char_to_utf16(&self, char_index: usize) -> usize {
        self.rope.char_to_utf16_cu(char_index.min(self.rope.len_chars()))
    }

    /// The character index of a UTF-16 offset.
    pub fn utf16_to_char(&self, utf16: usize) -> usize {
        self.rope.utf16_cu_to_char(utf16.min(self.rope.len_utf16_cu()))
    }

    /// Replaces the characters `start..end` with `text`.
    pub fn replace(&mut self, start: usize, end: usize, text: &str) {
        let len = self.rope.len_chars();
        let (start, end) = (start.min(len), end.min(len));
        let (start, end) = (start.min(end), start.max(end));
        if let Some(syntax) = &mut self.syntax {
            syntax.edit(&self.rope, self.rope.char_to_byte(start)..self.rope.char_to_byte(end), text);
        }
        let changes = [&self.indents, &self.lengths].map(|columns| columns.before_change(&self.rope, start, end));
        if start < end {
            self.rope.remove(start..end);
        }
        if !text.is_empty() {
            self.rope.insert(start, text);
        }
        for (columns, change) in [&mut self.indents, &mut self.lengths].into_iter().zip(changes) {
            if let Some(change) = change {
                columns.changed(&self.rope, change);
            }
        }
        // What is a variable can change anywhere.
        if self.is_template {
            self.syntax = self.syntax.as_ref().map(|syntax| Syntax::new(syntax.language()));
        }
    }

    /// The columns that each line is indented by; none for a blank line.
    pub(crate) fn line_indents(&self) -> impl Fn(usize) -> Option<usize> {
        self.indents.get(&self.rope, self.tab_size())
    }

    /// Goes over the columns that each line takes.
    pub(crate) fn each_line_length(&self, visit: impl FnMut((usize, u32))) {
        self.lengths.each(&self.rope, self.tab_size(), visit);
    }

    /// Takes the language of the file at `path` (its `FileType`), if it is small enough for
    /// language features. Parses nothing yet.
    pub fn set_language(&mut self, path: &Path) {
        self.path = Some(path.into());
        self.style = crate::code_style::of(path);
        self.indents = LineColumns::indents();
        self.lengths = LineColumns::lengths();
        let language = Language::for_path(path).filter(|_| self.language_features);
        if self.syntax.as_ref().map(|syntax| syntax.language().name) != language.map(|language| language.name) {
            self.syntax = language.map(Syntax::new);
        }
    }

    /// Takes `other`'s language, for a text compared with it.
    pub fn set_language_of(&mut self, other: &Self) {
        self.syntax = other.syntax.as_ref().filter(|_| self.language_features).map(|syntax| Syntax::new(syntax.language()));
        self.style = other.style.clone();
        self.indents = LineColumns::indents();
        self.lengths = LineColumns::lengths();
    }

    /// The file's name, if it has one.
    pub fn name(&self) -> Option<&str> {
        self.path()?.file_name()?.to_str()
    }

    /// The file's path as it was given with its language.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn syntax(&self) -> Option<&Syntax> {
        self.syntax.as_ref()
    }

    /// Whether the text's syntax tree is yet to be made (`parse`).
    pub fn needs_parsing(&self) -> bool {
        self.syntax.as_ref().is_some_and(|syntax| !syntax.is_parsed())
    }

    /// Makes the syntax tree, for this document and its clones; gives up after `budget`.
    /// Returns whether there is one now.
    pub fn parse(&self, budget: Option<std::time::Duration>) -> bool {
        self.syntax.as_ref().is_some_and(|syntax| syntax.parse(&self.code(), budget))
    }

    /// The syntax highlighting of the characters `range`, as character ranges.
    pub fn highlights(&self, range: std::ops::Range<usize>) -> Vec<Span> {
        let spans = self.syntax_highlights(range.clone());
        if !self.is_template {
            return spans;
        }
        let variables = variable_ranges(&self.rope).into_iter().filter(|variable| variable.start < range.end && range.start < variable.end);
        let variables: Vec<_> = variables.map(|range| Span::new(range, &["TEMPLATE_VARIABLE_ATTRIBUTES"])).collect();
        crate::editor::semantic::laid_over(spans, variables.iter(), |_, _| false)
    }

    fn syntax_highlights(&self, range: std::ops::Range<usize>) -> Vec<Span> {
        let Some(syntax) = &self.syntax else { return Vec::new() };
        let len = self.rope.len_chars();
        let bytes = self.rope.char_to_byte(range.start.min(len))..self.rope.char_to_byte(range.end.min(len));
        let mut spans = syntax.highlights(&self.code(), bytes);
        for span in &mut spans {
            // An old tree's ends may fall inside a character.
            span.range = self.rope.byte_to_char(span.range.start)..self.rope.byte_to_char(span.range.end);
        }
        spans
    }

    /// The parts of the characters `range` with a background of their own, each where it starts and ends.
    pub(crate) fn backdrops(&self, range: std::ops::Range<usize>) -> Vec<(jolt_syntax::Backdrop, std::ops::Range<usize>)> {
        let Some(syntax) = &self.syntax else { return Vec::new() };
        let len = self.rope.len_chars();
        let bytes = self.rope.char_to_byte(range.start.min(len))..self.rope.char_to_byte(range.end.min(len));
        let found = syntax.backdrops(&self.code(), bytes).into_iter();
        let char = |byte: usize| self.rope.byte_to_char(byte.min(self.rope.len_bytes()));
        found.map(|(kind, range)| (kind, char(range.start)..char(range.end))).collect()
    }

    /// The declarations with a line above them that start in the lines of the characters `range` or the next one.
    pub(crate) fn separators(&self, range: std::ops::Range<usize>) -> Vec<usize> {
        let Some(syntax) = &self.syntax else { return Vec::new() };
        let len = self.rope.len_chars();
        let next = (self.rope.char_to_line(range.end.min(len)) + 1).min(self.rope.len_lines());
        let bytes = self.rope.char_to_byte(range.start.min(len))..self.rope.line_to_byte(next);
        syntax.separators(&self.code(), bytes).into_iter().map(|byte| self.rope.byte_to_char(byte.min(self.rope.len_bytes()))).collect()
    }

    /// The parts over several lines that touch the characters `range`, by their starts.
    pub(crate) fn scopes(&self, range: std::ops::Range<usize>) -> Vec<std::ops::Range<usize>> {
        let Some(syntax) = &self.syntax else { return Vec::new() };
        let bytes = self.rope.char_to_byte(range.start)..self.rope.char_to_byte(range.end);
        let char = |byte: usize| self.rope.byte_to_char(byte.min(self.rope.len_bytes()));
        syntax.scopes(&self.code(), bytes).into_iter().map(|scope| char(scope.start)..char(scope.end)).collect()
    }

    /// What the character `offset` is in, the outermost first, with their places in characters.
    pub(crate) fn crumbs(&self, offset: usize) -> Vec<jolt_syntax::Crumb> {
        let Some(syntax) = &self.syntax else { return Vec::new() };
        let char = |byte: usize| self.rope.byte_to_char(byte.min(self.rope.len_bytes()));
        let mut crumbs = syntax.crumbs(&self.code(), self.rope.char_to_byte(offset.min(self.rope.len_chars())));
        for crumb in &mut crumbs {
            crumb.start = char(crumb.start);
            crumb.range = char(crumb.range.start)..char(crumb.range.end);
        }
        crumbs
    }

    /// The strings, characters and comments that touch the characters `range`.
    pub fn literals(&self, range: std::ops::Range<usize>) -> Vec<(std::ops::Range<usize>, jolt_syntax::Literal)> {
        let Some(syntax) = &self.syntax else { return Vec::new() };
        let bytes = self.rope.char_to_byte(range.start)..self.rope.char_to_byte(range.end);
        let mut literals = syntax.literals(&self.rope, bytes);
        for (literal, _) in &mut literals {
            *literal = self.rope.byte_to_char(literal.start)..self.rope.byte_to_char(literal.end);
        }
        literals
    }

    /// The escapes in strings in the characters `range`.
    pub fn escapes(&self, range: std::ops::Range<usize>) -> Vec<std::ops::Range<usize>> {
        let Some(syntax) = &self.syntax else { return Vec::new() };
        let bytes = self.rope.char_to_byte(range.start)..self.rope.char_to_byte(range.end);
        let escapes = syntax.escapes(bytes).into_iter().filter(|escape| escape.end <= self.rope.len_bytes());
        escapes.map(|escape| self.rope.byte_to_char(escape.start)..self.rope.byte_to_char(escape.end)).collect()
    }

    /// The columns of an indentation level, and whether it is a tab, as the text has it.
    pub fn indent_style(&self) -> (usize, bool) {
        crate::smart_keys::indent_style(self, self.syntax.as_ref().map(|syntax| syntax.language().typing()))
    }

    /// What is asked for its file.
    pub fn code_style(&self) -> &CodeStyle {
        &self.style
    }

    /// The document as it is with what is asked for its file now, if that is something else.
    pub(crate) fn with_new_code_style(&self) -> Option<Self> {
        let style = self.path.as_deref().map(crate::code_style::of).unwrap_or_default();
        (style != self.style).then(|| Self { style, indents: LineColumns::indents(), lengths: LineColumns::lengths(), ..self.clone() })
    }

    /// The document without what its text has for indentation: only what is asked for it, or its language's, counts.
    pub fn without_found_indents(&self) -> Self {
        Self { style: Arc::new(CodeStyle { detects_indents: false, ..self.code_style().clone() }), ..self.clone() }
    }

    /// The columns of a level and whether it is a tab, as most of its text has it, whatever is asked for it.
    pub fn found_indents(&self) -> (usize, bool) {
        crate::smart_keys::found_indents(self, self.without_found_indents().indent_style())
    }

    /// The columns of a tab.
    pub fn tab_size(&self) -> usize {
        let of_language = || self.syntax.as_ref().map(|syntax| syntax.language().typing().tab);
        self.style.tab_size.or_else(of_language).unwrap_or(crate::editor::TAB_SIZE)
    }

    /// The column where long lines are to end (`CodeStyleSettings.getRightMargin`).
    pub fn right_margin(&self) -> usize {
        self.style.right_margin.unwrap_or(crate::editor::RIGHT_MARGIN)
    }

    /// The format to save it in: `own`, the file's, but for what an empty file or a single line doesn't tell
    /// (`FileDocumentManagerImpl.getLineSeparator`, `EditorConfigEncodingCache.computeAndCacheEncoding`).
    pub fn wanted_format(&self, own: FileFormat) -> FileFormat {
        let endings = self.style.endings.filter(|_| self.line_count() == 1).unwrap_or(own.endings);
        let encoding = self.style.encoding.filter(|_| self.rope.len_chars() == 0).unwrap_or(own.encoding);
        FileFormat { encoding, endings }
    }

    /// What the Tab key inserts at a column.
    pub fn tab_text(&self, column: usize) -> String {
        let (level, tabs) = self.indent_style();
        if tabs { "\t".into() } else { " ".repeat(level - column % level) }
    }

    /// Whether the `<` or `>` at a character is a bracket around types.
    pub fn is_type_bracket(&self, offset: usize) -> bool {
        self.syntax.as_ref().is_some_and(|syntax| syntax.is_type_bracket(self.rope.char_to_byte(offset)))
    }

    /// Whether the characters on both sides of `offset` are of one token; in plain text they always are.
    pub fn is_within_token(&self, offset: usize) -> bool {
        self.syntax.as_ref().is_none_or(|syntax| syntax.is_within_token(self.rope.char_to_byte(offset)))
    }

    /// The byte ranges of the text's comments, parsing it if need be.
    pub fn comments(&self) -> Vec<std::ops::Range<usize>> {
        self.tokens(jolt_syntax::is_comment)
    }

    /// The byte ranges of the text's string literals, the escapes in them included.
    pub fn string_literals(&self) -> Vec<std::ops::Range<usize>> {
        self.tokens(jolt_syntax::is_string)
    }

    fn tokens(&self, wanted: fn(jolt_syntax::Keys) -> bool) -> Vec<std::ops::Range<usize>> {
        let Some(syntax) = self.syntax.as_ref().filter(|syntax| syntax.parse(&self.rope, None)) else { return Vec::new() };
        let mut tokens: Vec<std::ops::Range<usize>> = Vec::new();
        for span in syntax.highlights(&self.rope, 0..self.rope.len_bytes()) {
            if !wanted(span.keys) {
                continue;
            }
            match tokens.last_mut() {
                Some(last) if last.end == span.range.start => last.end = span.range.end,
                _ => tokens.push(span.range),
            }
        }
        tokens
    }

    /// The text of line `index` without its line break.
    pub fn line(&self, index: usize) -> String {
        self.line_slice(index, 0, usize::MAX)
    }
}

/// A live template's variables in its text, as characters.
fn variable_ranges(rope: &Rope) -> Vec<std::ops::Range<usize>> {
    let text = rope.to_string();
    let (mut found, mut at) = (Vec::new(), 0);
    for piece in crate::live_templates::pieces(&text) {
        let length = match piece {
            // One that is escaped is two.
            Piece::Text("$") if rope.get_char(at) == Some('$') && rope.get_char(at + 1) == Some('$') => 2,
            Piece::Text(text) => text.chars().count(),
            Piece::Variable(name) => name.len() + 2,
        };
        if matches!(piece, Piece::Variable(_)) {
            found.push(at..at + length);
        }
        at += length;
    }
    found
}

/// What opening a file produced.
#[derive(Clone)]
pub enum Opened {
    Text(Arc<Document>),
    /// Larger than [`CONTENT_LOAD_LIMIT`]: shown by the large-file viewer, not yet ported.
    TooLarge {
        size: u64,
    },
    /// Binary or unsupported encoding.
    Binary,
    Error(String),
}

pub fn open(path: &Path) -> Opened {
    let size = match std::fs::metadata(path) {
        Ok(meta) => meta.len(),
        Err(error) => return Opened::Error(error.to_string()),
    };
    if size > CONTENT_LOAD_LIMIT {
        return Opened::TooLarge { size };
    }
    match std::fs::read(path) {
        Ok(bytes) => opened(&bytes, path),
        Err(error) => Opened::Error(error.to_string()),
    }
}

/// The same for what has been read of a file named as `path` is.
pub fn opened(bytes: &[u8], path: &Path) -> Opened {
    if bytes.len() as u64 > CONTENT_LOAD_LIMIT {
        return Opened::TooLarge { size: bytes.len() as u64 };
    }
    decode(bytes).map_or(Opened::Binary, |mut doc| {
        doc.set_language(path);
        Opened::Text(Arc::new(doc))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_variables() {
        assert_eq!(variable_ranges(&Rope::from_str("é $$5 $A$ $B")), [6..9]);
        let mut document = Document::of_template("int é = $A$ + $B", Some("java"));
        assert_eq!(variable_ranges(document.rope()), [8..11]);
        document.replace(16, 16, "$;");
        assert_eq!(variable_ranges(document.rope()), [8..11, 14..17]);
        assert!(document.parse(None));
        assert_eq!(document.code().to_string(), "int é = _A_ + _B_;");
        let shown = document.highlights(0..document.len_chars());
        let keys: Vec<_> = shown.iter().map(|span| (span.range.clone(), span.keys[0])).collect();
        let variable = "TEMPLATE_VARIABLE_ATTRIBUTES";
        for expected in [(0..3, "DEFAULT_KEYWORD"), (8..11, variable), (14..17, variable)] {
            assert!(keys.contains(&expected), "{keys:?}");
        }
    }

    #[test]
    fn lines_without_breaks() {
        let document = Document::from_text("a\r\nbb\n\nc");
        assert_eq!(document.line_count(), 4);
        assert_eq!(document.line(0), "a");
        assert_eq!(document.line(1), "bb");
        assert_eq!(document.line(2), "");
        assert_eq!(document.line(3), "c");
    }

    #[test]
    fn replace_and_positions() {
        let mut document = Document::from_text("ab\ncd");
        document.replace(1, 4, "X");
        assert_eq!(document.line(0), "aXd");
        assert_eq!(document.position_of(2), (0, 2));
        let mut document = Document::from_text("é\n😀x");
        assert_eq!(document.char_to_utf16(3), 4);
        assert_eq!(document.char_to_utf16(4), 5);
        assert_eq!(document.utf16_to_char(5), 4);
        document.replace(2, 2, "\n");
        assert_eq!(document.line_count(), 3);
    }

    #[test]
    fn final_line_break_starts_an_empty_line() {
        assert_eq!(Document::from_text("a\n").line_count(), 2);
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Encoding {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
}
impl Encoding {
    pub fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf8Bom => "UTF-8 BOM",
            Self::Utf16Le => "UTF-16LE",
            Self::Utf16Be => "UTF-16BE",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Endings {
    #[default]
    Lf,
    Crlf,
    Cr,
    Mixed,
}
impl Endings {
    pub fn label(self) -> &'static str {
        match self {
            Self::Lf => "LF",
            Self::Crlf => "CRLF",
            Self::Cr => "CR",
            Self::Mixed => "Mixed",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FileFormat {
    pub encoding: Encoding,
    pub endings: Endings,
}

impl FileFormat {
    pub fn encode(self, document: &Document) -> Vec<u8> {
        let mut text = document.contents();
        if self.endings != Endings::Mixed {
            if text.contains('\r') {
                text = text.replace("\r\n", "\n").replace('\r', "\n");
            }
            match self.endings {
                Endings::Cr => text = text.replace('\n', "\r"),
                Endings::Crlf => text = text.replace('\n', "\r\n"),
                _ => {}
            }
        }
        match self.encoding {
            Encoding::Utf8 => text.into_bytes(),
            Encoding::Utf8Bom => {
                text.insert(0, '\u{feff}');
                text.into_bytes()
            }
            encoding => std::iter::once(0xfeff)
                .chain(text.encode_utf16())
                .flat_map(|unit| if encoding == Encoding::Utf16Le { unit.to_le_bytes() } else { unit.to_be_bytes() })
                .collect(),
        }
    }
}

/// LoadTextUtil detects the BOM before decoding. Never accept lossy replacement
/// characters on a failed decode. Preserve heterogeneous endings until converted.
pub fn decode(bytes: &[u8]) -> Option<Document> {
    let (encoding, mut text) = match bytes {
        [0xff, 0xfe, rest @ ..] | [0xfe, 0xff, rest @ ..] => {
            if rest.len() % 2 != 0 {
                return None;
            }
            let little = bytes[0] == 0xff;
            let units =
                rest.chunks_exact(2).map(|s| if little { u16::from_le_bytes([s[0], s[1]]) } else { u16::from_be_bytes([s[0], s[1]]) });
            (if little { Encoding::Utf16Le } else { Encoding::Utf16Be }, char::decode_utf16(units).collect::<Result<String, _>>().ok()?)
        }
        [0xef, 0xbb, 0xbf, rest @ ..] => (Encoding::Utf8Bom, std::str::from_utf8(rest).ok()?.to_owned()),
        _ => (Encoding::Utf8, std::str::from_utf8(bytes).ok()?.to_owned()),
    };
    if text.contains('\0') {
        return None;
    }
    let endings = if !text.contains('\r') {
        Endings::Lf
    } else if !text.contains('\n') {
        text = text.replace('\r', "\n");
        Endings::Cr
    } else {
        let remainder = text.replace("\r\n", "");
        if remainder.contains(['\r', '\n']) {
            Endings::Mixed
        } else {
            text = text.replace("\r\n", "\n");
            Endings::Crlf
        }
    };
    let mut doc = Document::from_text(&text);
    doc.format = FileFormat { encoding, endings };
    Some(doc)
}

#[cfg(test)]
mod format_tests {
    use super::*;
    #[test]
    fn lossless_round_trips() {
        let doc = Document::from_text("one\n😀\nno final newline");
        for encoding in [Encoding::Utf8, Encoding::Utf8Bom, Encoding::Utf16Le, Encoding::Utf16Be] {
            for endings in [Endings::Lf, Endings::Crlf, Endings::Cr] {
                let format = FileFormat { encoding, endings };
                let bytes = format.encode(&doc);
                let reread = decode(&bytes).unwrap();
                assert_eq!(reread.format, format);
                assert!(reread.same_text(&doc));
            }
        }
    }
    #[test]
    fn mixed_and_invalid() {
        let bytes = b"first\r\nsecond\nthird\r";
        let doc = decode(bytes).unwrap();
        assert_eq!(doc.format.encode(&doc), bytes);
        for invalid in [&b"a\0b"[..], &[0xff], &[0xfe, 0xff, 0], &[0xff, 0xfe, 0, 0xd8]] {
            assert!(decode(invalid).is_none());
        }
    }
}
