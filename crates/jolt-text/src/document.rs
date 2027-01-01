// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/util-rt/src/com/intellij/openapi/util/io/FileUtilRt.java (file size limits)
// - platform/core-impl/src/com/intellij/openapi/fileEditor/impl/LoadTextUtil.java

//! Documents: file text in a rope, so editing and line lookup stay cheap however large the file.

use std::sync::Arc;

use jolt_syntax::{Language, Span, Syntax};
use jolt_util::machine_path::MachinePath;
use ropey::Rope;

use crate::charset::{Charset, Detected};
use crate::code_style::CodeStyle;
use crate::line_columns::LineColumns;
use crate::template_text::Piece;

/// Above this size language features are off and the file is not sent to language servers
/// (`FileUtilRt.DEFAULT_INTELLISENSE_LIMIT`).
pub const INTELLISENSE_LIMIT: u64 = 2500 * 1024;

/// Above this size the file is not loaded as a document (`FileUtilRt.LARGE_FOR_CONTENT_LOADING`).
/// Such files will open in a read-only, paged viewer.
pub const CONTENT_LOAD_LIMIT: u64 = 20 * 1024 * 1024;

/// `CodeStyleDefaults.DEFAULT_TAB_SIZE`.
pub const TAB_SIZE: usize = 4;
/// `CodeStyleSettings.RIGHT_MARGIN`.
pub const RIGHT_MARGIN: usize = 120;

#[derive(Clone)]
pub struct Document {
    rope: Rope,
    pub format: FileFormat,
    /// What in the file told its encoding.
    pub detected: Option<Detected>,
    /// The file's bytes, if the text doesn't give them again: it was read in a wrong encoding.
    pub misread: Option<Arc<[u8]>>,
    /// Whether the file is small enough for language features.
    pub language_features: bool,
    /// The syntax tree, for a text in a known language (`set_language`).
    syntax: Option<Syntax>,
    /// The name of the file it was given (`set_language`).
    path: Option<Arc<MachinePath>>,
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
            detected: None,
            misread: None,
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
    pub fn set_template_language(&mut self, language: Option<&str>) {
        self.syntax = language.and_then(Language::named).map(Syntax::new);
    }

    pub fn is_template(&self) -> bool {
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

    /// Whether a line has more than `limit` characters, without its line break.
    pub fn has_line_over(&self, limit: usize) -> bool {
        if self.len_chars() <= limit {
            return false;
        }
        // A line of so many characters has at least as many bytes: few come that far.
        let (mut bytes, mut start) = (0, 0);
        for chunk in self.rope.chunks() {
            for (at, _) in chunk.match_indices('\n') {
                if bytes + at - start > limit && self.line_len(self.rope.byte_to_line(start)) > limit {
                    return true;
                }
                start = bytes + at + 1;
            }
            bytes += chunk.len();
        }
        bytes - start > limit && self.line_len(self.rope.byte_to_line(start)) > limit
    }

    pub fn rope(&self) -> &Rope {
        &self.rope
    }

    /// The column where the character at `column` of a line shows, tabs being wider than others.
    pub fn visual_column(&self, line: usize, column: usize) -> usize {
        crate::line_columns::visual_column(&self.line_slice(line, 0, column), self.tab_size())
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

    /// What to replace so that line breaks of two characters, which a file with mixed ones keeps, go as a whole and none come of
    /// others that meet. A language server couldn't be told of half a break either, as it has no column.
    pub fn with_whole_breaks(&self, (start, end): (usize, usize), inserted: String) -> (usize, usize, String) {
        let is_at = |at: usize, char| self.rope.get_char(at) == Some(char);
        let is_inside = |at: usize| at > 0 && is_at(at - 1, '\r') && is_at(at, '\n');
        let is_empty = start == end;
        let (start, end) = match (is_inside(start), is_inside(end)) {
            (true, _) if is_empty => (start - 1, start - 1),
            (before, after) => (start - usize::from(before), end + usize::from(after)),
        };
        let comes_first = inserted.chars().next().or_else(|| self.rope.get_char(end));
        if start > 0 && is_at(start - 1, '\r') && comes_first == Some('\n') {
            return (start - 1, end, format!("\n{inserted}"));
        }
        (start, end, inserted)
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
    pub fn line_indents(&self) -> impl Fn(usize) -> Option<usize> {
        self.indents.get(&self.rope, self.tab_size())
    }

    /// Goes over how many columns' room each line takes.
    pub fn each_line_length(&self, visit: impl FnMut((usize, u32))) {
        self.lengths.each(&self.rope, self.tab_size(), visit);
    }

    /// The same without what is asked for the file's code style.
    pub fn set_file(&mut self, path: &MachinePath) {
        self.path = Some(path.into());
        let language = Language::for_path(path).filter(|_| self.language_features);
        if self.syntax.as_ref().map(|syntax| syntax.language().name) != language.map(|language| language.name) {
            self.syntax = language.map(Syntax::new);
        }
    }

    /// Takes the language of the file at `path` (its `FileType`), if it is small enough for
    /// language features. Parses nothing yet.
    pub fn set_language(&mut self, path: &MachinePath) {
        self.set_file(path);
        self.style = crate::code_style::of(path);
        self.indents = LineColumns::indents();
        self.lengths = LineColumns::lengths();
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
    pub fn path(&self) -> Option<&MachinePath> {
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
        jolt_syntax::laid_over(spans, variables.iter(), |_, _| false)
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
    pub fn backdrops(&self, range: std::ops::Range<usize>) -> Vec<(jolt_syntax::Backdrop, std::ops::Range<usize>)> {
        let Some(syntax) = &self.syntax else { return Vec::new() };
        let len = self.rope.len_chars();
        let bytes = self.rope.char_to_byte(range.start.min(len))..self.rope.char_to_byte(range.end.min(len));
        let found = syntax.backdrops(&self.code(), bytes).into_iter();
        let char = |byte: usize| self.rope.byte_to_char(byte.min(self.rope.len_bytes()));
        found.map(|(kind, range)| (kind, char(range.start)..char(range.end))).collect()
    }

    /// The declarations with a line above them that start in the lines of the characters `range` or the next one.
    pub fn separators(&self, range: std::ops::Range<usize>) -> Vec<usize> {
        let Some(syntax) = &self.syntax else { return Vec::new() };
        let len = self.rope.len_chars();
        let next = (self.rope.char_to_line(range.end.min(len)) + 1).min(self.rope.len_lines());
        let bytes = self.rope.char_to_byte(range.start.min(len))..self.rope.line_to_byte(next);
        syntax.separators(&self.code(), bytes).into_iter().map(|byte| self.rope.byte_to_char(byte.min(self.rope.len_bytes()))).collect()
    }

    /// The parts over several lines that touch the characters `range`, by their starts.
    pub fn scopes(&self, range: std::ops::Range<usize>) -> Vec<std::ops::Range<usize>> {
        let Some(syntax) = &self.syntax else { return Vec::new() };
        let bytes = self.rope.char_to_byte(range.start)..self.rope.char_to_byte(range.end);
        let char = |byte: usize| self.rope.byte_to_char(byte.min(self.rope.len_bytes()));
        syntax.scopes(&self.code(), bytes).into_iter().map(|scope| char(scope.start)..char(scope.end)).collect()
    }

    /// What the character `offset` is in, the outermost first, with their places in characters.
    pub fn crumbs(&self, offset: usize) -> Vec<jolt_syntax::Crumb> {
        let Some(syntax) = &self.syntax else { return Vec::new() };
        let char = |byte: usize| self.rope.byte_to_char(byte.min(self.rope.len_bytes()));
        let mut crumbs = syntax.crumbs(&self.code(), self.rope.char_to_byte(offset.min(self.rope.len_chars())));
        for crumb in &mut crumbs {
            crumb.start = char(crumb.start);
            crumb.range = char(crumb.range.start)..char(crumb.range.end);
        }
        crumbs
    }

    /// The start of what the opening bracket at a character belongs to, if it starts something with a body.
    pub fn construct_start(&self, offset: usize) -> usize {
        let Some(syntax) = self.syntax.as_ref().filter(|_| offset < self.rope.len_chars()) else { return offset };
        self.byte_to_char(syntax.construct_start(&self.code(), self.rope.char_to_byte(offset))).min(offset)
    }

    /// The name of what a range of the text declares.
    pub fn declared_name(&self, range: std::ops::Range<usize>) -> Option<std::ops::Range<usize>> {
        let bytes = self.char_to_byte(range.start)..self.char_to_byte(range.end);
        let name = self.syntax.as_ref()?.declared_name(&self.code(), bytes)?;
        Some(self.byte_to_char(name.start)..self.byte_to_char(name.end))
    }

    /// The path of a file that the text at a place is for, and what it is in, by its characters.
    pub fn path_at(&self, offset: usize) -> Option<jolt_syntax::PathPlace> {
        let place = self.syntax.as_ref()?.path_at(&self.code(), self.char_to_byte(offset))?;
        Some(jolt_syntax::PathPlace { range: self.byte_to_char(place.range.start)..self.byte_to_char(place.range.end), ..place })
    }

    /// The start of the element that a fold is a part of.
    pub fn folded_start(&self, fold: std::ops::Range<usize>) -> usize {
        let Some(syntax) = &self.syntax else { return fold.start };
        let bytes = self.char_to_byte(fold.start)..self.char_to_byte(fold.end);
        self.byte_to_char(syntax.folded_start(&self.code(), bytes)).min(fold.start)
    }

    /// The declarations around a character without their bodies, from the innermost out.
    pub fn declarations(&self, offset: usize) -> Vec<std::ops::Range<usize>> {
        let Some(syntax) = &self.syntax else { return Vec::new() };
        let found = syntax.declarations(&self.code(), self.char_to_byte(offset)).into_iter();
        found.map(|range| self.byte_to_char(range.start)..self.byte_to_char(range.end)).collect()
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
        crate::indents::indent_style(self, self.syntax.as_ref().map(|syntax| syntax.language().typing()))
    }

    /// What is asked for its file.
    pub fn code_style(&self) -> &CodeStyle {
        &self.style
    }

    /// The document as it is with what is asked for its file now, if that is something else.
    pub fn with_new_code_style(&self) -> Option<Self> {
        let style = self.path.as_deref().map(crate::code_style::of).unwrap_or_default();
        (style != self.style).then(|| Self { style, indents: LineColumns::indents(), lengths: LineColumns::lengths(), ..self.clone() })
    }

    /// The document without what its text has for indentation: only what is asked for it, or its language's, counts.
    pub fn without_found_indents(&self) -> Self {
        Self { style: Arc::new(CodeStyle { detects_indents: false, ..self.code_style().clone() }), ..self.clone() }
    }

    /// The columns of a level and whether it is a tab, as most of its text has it, whatever is asked for it.
    pub fn found_indents(&self) -> (usize, bool) {
        crate::indents::found_indents(self, self.without_found_indents().indent_style())
    }

    /// The columns of a tab.
    pub fn tab_size(&self) -> usize {
        let of_language = || self.syntax.as_ref().map(|syntax| syntax.language().typing().tab);
        self.style.tab_size.or_else(of_language).unwrap_or(TAB_SIZE)
    }

    /// The column where long lines are to end (`CodeStyleSettings.getRightMargin`).
    pub fn right_margin(&self) -> usize {
        self.style.right_margin.unwrap_or(RIGHT_MARGIN)
    }

    /// The format to save it in: `own`, the file's, but for what an empty file or a single line doesn't tell
    /// (`FileDocumentManagerImpl.getLineSeparator`, `EditorConfigEncodingCache.computeAndCacheEncoding`).
    pub fn wanted_format(&self, own: FileFormat) -> FileFormat {
        let endings = self.style.endings.filter(|_| self.line_count() == 1).unwrap_or(own.endings);
        let (charset, bom) = self.style.charset.filter(|_| self.rope.len_chars() == 0).unwrap_or((own.charset, own.bom));
        FileFormat { charset, bom, endings }
    }

    /// The encoding that is asked for its file, and whether with a byte order mark.
    pub fn wanted_encoding(&self) -> Option<(Charset, bool)> {
        self.style.charset
    }

    /// The encoding that its text says it is in.
    pub fn declared_charset(&self) -> Option<Charset> {
        let language = self.path.as_deref().and_then(Language::for_path).map(|language| language.name);
        let has_declarations = crate::charset::has_declarations(language);
        has_declarations.then(|| crate::charset::from_content(&self.contents(), language)).flatten()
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
    for piece in crate::template_text::pieces(&text) {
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
    /// An image for the image editor. Decoding is deferred until it is shown.
    Image(Arc<[u8]>),
    /// Binary or unsupported encoding.
    Binary,
    Error(String),
}

pub fn open(path: &std::path::Path) -> Opened {
    let size = match std::fs::metadata(path) {
        Ok(meta) => meta.len(),
        Err(error) => return Opened::Error(error.to_string()),
    };
    if size > CONTENT_LOAD_LIMIT {
        return Opened::TooLarge { size };
    }
    match std::fs::read(path) {
        Ok(bytes) => opened(&bytes, MachinePath::new(path)),
        Err(error) => Opened::Error(error.to_string()),
    }
}

/// The same for what has been read of a file named as `path` is.
pub fn opened(bytes: &[u8], path: &MachinePath) -> Opened {
    if bytes.len() as u64 > CONTENT_LOAD_LIMIT {
        return Opened::TooLarge { size: bytes.len() as u64 };
    }
    if path.file_name().and_then(|name| crate::file_types::of_name(&name.to_string_lossy())).is_some_and(|kind| kind.name == "Image") {
        return Opened::Image(bytes.into());
    }
    decode(bytes, path).map_or(Opened::Binary, |document| Opened::Text(Arc::new(document)))
}

/// Whether the texts of files with this path may say what encoding they are in.
pub fn may_declare_charset(path: &MachinePath) -> bool {
    crate::charset::has_declarations(Language::for_path(path).map(|language| language.name))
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
    fn line_breaks_stay_whole() {
        let changed = |start: usize, end: usize, inserted: &str| {
            let mut document = Document::from_text("ab\r\ncd\ref\n");
            let (start, end, inserted) = document.with_whole_breaks((start, end), inserted.into());
            document.replace(start, end, &inserted);
            document.contents()
        };
        // Backspace and Delete at a break, and an edit between its characters.
        assert_eq!([changed(3, 4, ""), changed(2, 3, "")], ["abcd\ref\n", "abcd\ref\n"]);
        assert_eq!(changed(3, 3, "x"), "abx\r\ncd\ref\n");
        assert_eq!(changed(1, 3, "x"), "axcd\ref\n");
        // Two breaks stay two.
        assert_eq!(changed(7, 7, "\n"), "ab\r\ncd\n\nef\n");
        assert_eq!(changed(7, 9, ""), "ab\r\ncd\n\n");
        assert_eq!(changed(4, 6, "x"), "ab\r\nx\ref\n");
    }

    #[test]
    fn final_line_break_starts_an_empty_line() {
        assert_eq!(Document::from_text("a\n").line_count(), 2);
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
    pub charset: Charset,
    /// Whether it starts with a byte order mark.
    pub bom: bool,
    pub endings: Endings,
}

impl FileFormat {
    /// `AddBomAction`: whether there is a byte order mark for the encoding, and none yet.
    pub fn can_have_bom(self) -> bool {
        !self.bom && self.charset.possible_bom().is_some()
    }

    /// `VirtualFile.setCharset`: a byte order mark stays only if it can be one of the new encoding.
    pub fn with_charset(self, charset: Charset) -> Self {
        let is_kept = self.bom && self.charset == charset;
        Self { charset, bom: is_kept || charset.mandatory_bom().is_some(), ..self }
    }

    /// `LoadTextUtil.charsetForWriting`: the format to write a text in, which may name another encoding itself. That one is taken
    /// if it has all characters of the text, or if the old one lacks some too.
    pub fn for_writing(self, document: &Document) -> Self {
        let language = document.path.as_deref().and_then(Language::for_path).map(|language| language.name);
        // The first bytes count more than what the text says.
        if self.bom || !crate::charset::has_declarations(language) {
            return self;
        }
        let text = document.contents();
        match crate::charset::from_content(&text, language) {
            Some(own) if own != self.charset => {
                let is_better = own.unmappable(&text).is_empty() || !self.charset.unmappable(&text).is_empty();
                if is_better { self.with_charset(own) } else { self }
            }
            _ => self,
        }
    }

    pub fn encode(self, document: &Document) -> Vec<u8> {
        let mut text = document.contents();
        if self.endings != Endings::Mixed {
            if text.contains('\r') {
                text = convert_line_separators(&text);
            }
            match self.endings {
                Endings::Cr => text = text.replace('\n', "\r"),
                Endings::Crlf => text = text.replace('\n', "\r\n"),
                _ => {}
            }
        }
        let bom = self.charset.possible_bom().filter(|_| self.bom).unwrap_or_default();
        [bom, &self.charset.encode(&text).0].concat()
    }
}

/// `LoadTextUtil.getTextByBinaryPresentation`: the text of the file at `path`, or none if it isn't one. Heterogeneous endings
/// stay until they are converted.
pub fn decode(bytes: &[u8], path: &MachinePath) -> Option<Document> {
    let mut document = read(bytes, path, crate::charset::expected(path))?;
    document.set_language(path);
    Some(document)
}

/// The same for a file of which this is `expected`, without what is asked for its code style.
pub fn read(bytes: &[u8], path: &MachinePath, expected: crate::charset::Expected) -> Option<Document> {
    let language = Language::for_path(path).map(|language| language.name);
    let reading = crate::charset::detect(bytes, language, expected)?;
    let mut document = decode_in(bytes, reading.charset);
    document.detected = reading.detected;
    document.set_file(path);
    Some(document)
}

/// The same for the content that the file had in a revision.
pub fn read_revision(bytes: &[u8], path: &MachinePath, expected: crate::charset::Expected) -> Document {
    let language = Language::for_path(path).map(|language| language.name);
    decode_in(bytes, crate::charset::of_revision(bytes, language, expected.charset, expected.of_type))
}

/// `StringUtil.convertLineSeparators`.
pub fn convert_line_separators(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// The text of `bytes` in that encoding, without the byte order mark.
pub fn decode_in(bytes: &[u8], charset: Charset) -> Document {
    let bom = charset.possible_bom().filter(|bom| bytes.starts_with(bom)).unwrap_or_default();
    let (text, is_lossy) = charset.decode(&bytes[bom.len()..]);
    let mut text = text.into_owned();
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
    let mut document = Document::from_text(&text);
    document.format = FileFormat { charset, bom: !bom.is_empty(), endings };
    // `LossyEncodingInspection.isGoodCharset`.
    if is_lossy || charset != Charset::UTF_8 && document.format.encode(&document) != bytes {
        document.misread = Some(bytes.into());
    }
    document
}

#[cfg(test)]
mod format_tests {
    use rand::prelude::*;

    use super::*;

    /// A file that is saved as it was read has the same bytes, in every encoding, or it is known that some were misread.
    #[test]
    fn finds_lines_over_a_length() {
        for (text, longest) in
            [("", 0), ("abc", 3), ("ab\nabcd\nabc", 4), ("ab\n日本語日本\nabcd", 5), ("abcd\r\nab", 4), ("a\n\nabcde\n", 5)]
        {
            let document = Document::from_text(text);
            let over: Vec<_> = (0..8).map(|limit| document.has_line_over(limit)).collect();
            assert_eq!(over, (0..8).map(|limit| longest > limit).collect::<Vec<_>>(), "{text:?}");
        }
    }

    #[test]
    fn any_bytes() {
        (0..100).for_each(|seed| any_bytes_of(StdRng::seed_from_u64(seed)));
    }

    fn any_bytes_of(mut random: StdRng) {
        const PIECES: [&[u8]; 14] = [
            b"a",
            b"b\n",
            b"\r\n",
            b"\n",
            b"\r",
            b"\0",
            b"\0\n",
            b"\xe9",
            "é日😀".as_bytes(),
            b"\xef\xbb\xbf",
            b"\xff\xfe",
            b"\xfe\xff",
            b"\x1b$B",
            b"\x0c",
        ];
        for charset in Charset::all() {
            let mut bytes: Vec<u8> = charset.possible_bom().filter(|_| random.random_bool(0.3)).unwrap_or_default().to_vec();
            if random.random() {
                let format = FileFormat {
                    charset,
                    bom: false,
                    endings: *[Endings::Lf, Endings::Crlf, Endings::Cr].choose(&mut random).expect("one"),
                };
                bytes.extend(format.encode(&Document::from_text("a\nb é\n\nяж 日本 😀")));
            }
            for _ in 0..random.random_range(0..8) {
                match random.random_range(0..4) {
                    0 => bytes.push(random.random()),
                    1 if !bytes.is_empty() => drop(bytes.remove(random.random_range(0..bytes.len()))),
                    _ => bytes.extend(*PIECES.choose(&mut random).expect("some")),
                }
            }
            let document = decode_in(&bytes, charset);
            assert!(
                document.misread.is_some() || document.format.encode(&document) == bytes,
                "{} {bytes:x?}: {:?}",
                charset.name(),
                document.contents()
            );
            decode(&bytes, MachinePath::new(["a.txt", "a.html", "a.py", "a.properties"].choose(&mut random).expect("a name")));
        }
    }

    #[test]
    fn lossless_round_trips() {
        let doc = Document::from_text("one\n😀\nno final newline");
        for (charset, bom) in [(Charset::UTF_8, false), (Charset::UTF_8, true), (Charset::UTF_16LE, true), (Charset::UTF_16BE, true)] {
            for endings in [Endings::Lf, Endings::Crlf, Endings::Cr] {
                let format = FileFormat { charset, bom, endings };
                let bytes = format.encode(&doc);
                let reread = decode(&bytes, MachinePath::new("")).unwrap();
                assert_eq!(reread.format, format);
                assert!(reread.same_text(&doc) && reread.misread.is_none());
            }
        }
    }
    #[test]
    fn mixed_and_invalid() {
        let bytes = b"first\r\nsecond\nthird\r";
        let doc = decode(bytes, MachinePath::new("")).unwrap();
        assert_eq!(doc.format.encode(&doc), bytes);
        assert!(decode(b"a\0b", MachinePath::new("")).is_none());
        // Half a character after a byte order mark.
        for cut in [&[0xfe, 0xff, 0][..], &[0xff, 0xfe, 0, 0xd8], &[0xff]] {
            let document = decode(cut, MachinePath::new("")).unwrap();
            assert_eq!((document.contents().as_str(), document.misread.as_deref()), ("\u{fffd}", Some(cut)));
        }
    }

    #[test]
    fn wrong_encodings() {
        let bytes = b"caf\xe9\r\n";
        let wrong = decode_in(bytes, Charset::UTF_8);
        assert_eq!((wrong.contents().as_str(), wrong.misread.as_deref()), ("caf\u{fffd}\n", Some(&bytes[..])));
        let right = decode_in(bytes, Charset::ISO_8859_1);
        assert_eq!((right.contents().as_str(), right.misread.is_none(), right.format.endings), ("café\n", true, Endings::Crlf));
        assert_eq!(right.format.encode(&right), bytes);
    }

    #[test]
    fn written_as_the_text_says() {
        let written = |text: &str, name: &str, charset| {
            let mut document = Document::from_text(text);
            document.set_language(MachinePath::new(name));
            FileFormat { charset, ..Default::default() }.for_writing(&document).charset.name()
        };
        let xml = |charset: &str, text: &str| format!("<?xml version=\"1.0\" encoding=\"{charset}\"?><a>{text}</a>");
        assert_eq!(written(&xml("ISO-8859-1", "é"), "a.xml", Charset::UTF_8), "ISO-8859-1");
        // Not if characters would be lost.
        assert_eq!(written(&xml("ISO-8859-1", "☃"), "a.xml", Charset::UTF_8), "UTF-8");
        assert_eq!(written("<a>é</a>", "a.xml", Charset::ISO_8859_1), "UTF-8");
        assert_eq!(written("é", "a.txt", Charset::ISO_8859_1), "ISO-8859-1");
        assert_eq!(written("# coding: latin-1\n'é'", "a.py", Charset::UTF_8), "ISO-8859-1");
        let marked = FileFormat { charset: Charset::UTF_8, bom: true, ..Default::default() };
        assert_eq!((marked.with_charset(Charset::UTF_8).bom, marked.with_charset(Charset::ISO_8859_1).bom), (true, false));
        assert!(marked.with_charset(Charset::UTF_16LE).bom);
    }
}
