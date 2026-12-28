// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/htmltools/backend/src/com/intellij/htmltools/xml/util/HtmlReferenceProvider.java
// - plugins/markdown/core/src/org/intellij/plugins/markdown/lang/references/MarkdownPathReferenceProvider.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/lang/references/ReferenceUtil.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/lang/parser/at/MarkdownAtPathLexer.kt
// - plugins/markdown/core/backend/src/com/intellij/markdown/backend/completion/MarkdownSlashPathCompletionContributor.kt
// - plugins/sh/backend/src/com/intellij/sh/backend/completion/ShFilePathCompletionContributor.java

//! The places in a text that hold the path of a file. They are read from the text around the caret, as the tree of a line that
//! is being written often doesn't have them yet; the tree tells which language is there.

use std::ops::Range;

use ropey::Rope;
use tree_sitter::{Node, Tree};

use crate::typing::{Literal, collect};
use crate::{Syntax, for_each_tree_in};

/// How far around a place its tag or line is looked at, in bytes.
const REACH: usize = 2000;
/// A longer string isn't a path.
const LONGEST_STRING: usize = 500;

/// What a path is written in, which tells where it starts from and how names are written in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathKind {
    /// An address in an attribute of HTML or XML.
    Address,
    /// One of several in an attribute (`srcset`), whose names are written as they are.
    Listed,
    /// The destination of a link in Markdown.
    Link,
    /// The same of a picture, which can start from the project's folder too.
    Image,
    /// Named in a text: `@docs/a.md`.
    Mention,
    /// A relative one between backticks.
    Code,
    /// A name after `/` or `./` in a paragraph, up to the caret.
    Prose,
    /// A string in code, which may be something else.
    Text,
    /// A word of a shell script.
    Shell,
}

/// The files that fit a place (`getSuitableFileTypes`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathFiles {
    Any,
    Images,
    /// Those of a language.
    Of(&'static str),
}

/// The path that a place is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathPlace {
    /// All of it, without what follows a `?` or `#`.
    pub range: Range<usize>,
    pub kind: PathKind,
    pub files: PathFiles,
}

/// An attribute with its tag, all in lower case but the values.
struct Attribute {
    tag: String,
    name: String,
    value: Range<usize>,
    others: Vec<(String, String)>,
}

impl Attribute {
    fn other(&self, name: &str) -> Option<&str> {
        self.others.iter().find(|(other, _)| other == name).map(|(_, value)| value.as_str())
    }
}

/// The attribute whose value the byte `at` is in.
fn attribute_at(text: &str, at: usize) -> Option<Attribute> {
    let starts = text[..at].rmatch_indices('<').map(|(start, _)| start);
    // One can be in the value of a tag around it.
    starts.into_iter().find_map(|start| attribute_in_tag(text, start, at))
}

fn attribute_in_tag(text: &str, start: usize, at: usize) -> Option<Attribute> {
    let find = |from: usize, ends: &dyn Fn(char) -> bool| text[from..].find(ends).map_or(text.len(), |len| from + len);
    let skip = |from: usize| find(from, &|c| !c.is_whitespace());
    let name_end = |from: usize| find(from, &|c| c.is_whitespace() || matches!(c, '=' | '>' | '/' | '<' | '"' | '\''));
    let first = text[start + 1..].chars().next()?;
    if !first.is_alphabetic() {
        return None;
    }
    let mut end = name_end(start + 1);
    let tag = text[start + 1..end].to_lowercase();
    let mut found = None;
    let mut others = Vec::new();
    loop {
        let from = skip(end);
        let next = text[from..].chars().next();
        // What is after the tag doesn't count, nor a tag that ended before.
        if next.is_none_or(|next| matches!(next, '>' | '<')) || found.is_none() && from > at {
            break;
        }
        end = name_end(from);
        if end == from {
            end = from + next.map_or(1, char::len_utf8);
            continue;
        }
        let name = text[from..end].to_lowercase();
        let equals = skip(end);
        if !text[equals..].starts_with('=') {
            continue;
        }
        let value = skip(equals + 1);
        let quote = text[value..].chars().next().filter(|quote| matches!(quote, '"' | '\''));
        let range = match quote {
            Some(quote) => value + 1..find(value + 1, &|c| c == quote),
            // Right after the sign the value isn't written yet.
            None if value > equals + 1 && (equals + 1..value).contains(&at) => at..at,
            None => value..find(value, &|c| c.is_whitespace() || c == '>'),
        };
        end = range.end + quote.map_or(0, |_| 1).min(text.len() - range.end);
        if range.start <= at && at <= range.end {
            // Without its second quote it goes on into other tags.
            let is_outside = |c: char| matches!(c, '<' | '>' | '\n');
            if text[range.start..at].contains(is_outside) {
                return None;
            }
            let value = range.start..find(at, &is_outside).min(range.end);
            found = Some((name, value));
        } else {
            others.push((name, text[range].to_owned()));
        }
    }
    found.map(|(name, value)| Attribute { tag, name, value, others })
}

/// The path in `range` of a text that `at` is in: without the space around it and what follows a `?` or `#`. None for an
/// address with a protocol or a host.
fn path_in(text: &str, range: Range<usize>, at: usize) -> Option<Range<usize>> {
    let value = &text[range.clone()];
    let start = range.start + value.len() - value.trim_start().len();
    let start = start.min(at);
    let rest = &text[start..range.end];
    let end = start + rest.find(['#', '?']).unwrap_or(rest.trim_end().len());
    let path = &text[start..end.max(start)];
    let has_protocol = path.find(':').is_some_and(|colon| {
        path[..colon].chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
            && path.starts_with(|c: char| c.is_ascii_alphabetic())
    });
    (at <= end && !has_protocol && !path.starts_with("//")).then_some(start..end)
}

/// The files for a content type (`findFileType`).
fn files_of_type(content_type: &str) -> PathFiles {
    match content_type.trim() {
        "text/css" => PathFiles::Of("css"),
        "text/javascript" | "application/javascript" | "module" => PathFiles::Of("javascript"),
        _ => PathFiles::Any,
    }
}

/// `findFileTypeByRel` and the type of a `link`.
fn files_of_link(link: &Attribute) -> PathFiles {
    for word in link.other("rel").unwrap_or_default().split(' ') {
        if word.eq_ignore_ascii_case("stylesheet") {
            return PathFiles::Of("css");
        }
        if word.contains("icon") || word.contains("image") {
            return PathFiles::Images;
        }
    }
    files_of_type(link.other("type").unwrap_or("text/css"))
}

/// The path in an attribute of HTML (`isAcceptableAttributeValue`, `getReferencesByElement`).
fn in_html(text: &str, at: usize) -> Option<PathPlace> {
    let attribute = attribute_at(text, at)?;
    let files = match (attribute.tag.as_str(), attribute.name.as_str()) {
        ("img" | "source", "srcset") => {
            let start = text[attribute.value.start..at].rfind(',').map_or(attribute.value.start, |comma| attribute.value.start + comma + 1);
            let end = text[at..attribute.value.end].find(',').map_or(attribute.value.end, |comma| at + comma);
            let mut range = path_in(text, start..end, at)?;
            // The size is after it.
            range.end = text[range.clone()].find(char::is_whitespace).map_or(range.end, |len| range.start + len);
            return (at <= range.end).then_some(PathPlace { range, kind: PathKind::Listed, files: PathFiles::Images });
        }
        ("img", "src") => PathFiles::Images,
        ("script", "src") => attribute.other("type").map_or(PathFiles::Any, files_of_type),
        ("link", "href") => files_of_link(&attribute),
        ("input", "src") if attribute.other("type").is_some_and(|kind| kind.eq_ignore_ascii_case("image")) => PathFiles::Any,
        ("frame" | "iframe" | "video" | "audio" | "track" | "source" | "embed", "src") => PathFiles::Any,
        ("a" | "area", "href") | ("form", "action") | ("object", "data") | ("video", "poster") | (_, "background") => PathFiles::Any,
        _ => return None,
    };
    Some(PathPlace { range: path_in(text, attribute.value, at)?, kind: PathKind::Address, files })
}

/// The path of a file that a file of XML takes in: `xi:include`, `xs:include`, `xs:import`, `xsl:import` and others.
fn in_xml(text: &str, at: usize) -> Option<PathPlace> {
    let attribute = attribute_at(text, at)?;
    let tag = attribute.tag.rsplit(':').next().unwrap_or_default();
    let takes_in = matches!((tag, attribute.name.as_str()), ("include" | "import" | "redefine", "href" | "schemalocation"));
    let range = takes_in.then(|| path_in(text, attribute.value, at))??;
    Some(PathPlace { range, kind: PathKind::Address, files: PathFiles::Any })
}

/// The number of backslashes right before a place is odd.
fn is_escaped(text: &str, at: usize) -> bool {
    text[..at].bytes().rev().take_while(|byte| *byte == b'\\').count() % 2 == 1
}

/// Where a link's destination that starts at `start` ends: before the space or the parenthesis after it.
fn destination(line: &str, start: usize) -> Range<usize> {
    if line[start..].starts_with('<') {
        let end = line[start + 1..].find('>').map_or(line.len(), |len| start + 1 + len);
        return start + 1..end;
    }
    let mut depth = 0;
    for (i, c) in line[start..].char_indices().map(|(i, c)| (start + i, c)) {
        match c {
            '(' if !is_escaped(line, i) => depth += 1,
            ')' if !is_escaped(line, i) && depth == 0 => return start..i,
            ')' if !is_escaped(line, i) => depth -= 1,
            c if c.is_whitespace() => return start..i,
            _ => {}
        }
    }
    start..line.len()
}

/// Whether the `]` at `end` ends the text of a picture, or of a link. None if nothing starts there.
fn is_picture(line: &str, end: usize) -> Option<bool> {
    let mut depth = 0;
    for (i, c) in line[..end].char_indices().rev() {
        match c {
            ']' if !is_escaped(line, i) => depth += 1,
            '[' if !is_escaped(line, i) && depth > 0 => depth -= 1,
            '[' if !is_escaped(line, i) => return Some(line[..i].ends_with('!')),
            _ => {}
        }
    }
    None
}

/// What is between backticks around a place.
fn code_span(line: &str, at: usize) -> Option<Range<usize>> {
    let mut from = 0;
    while let Some(open) = line[from..].find('`').map(|len| from + len).filter(|open| *open < at) {
        let len = line[open..].bytes().take_while(|byte| *byte == b'`').count();
        let (start, mark) = (open + len, "`".repeat(len));
        let runs = line[start..].match_indices(mark.as_str()).map(|(i, _)| start + i);
        let is_whole = |i: &usize| !line[..*i].ends_with('`') && !line[i + len..].starts_with('`');
        from = match runs.into_iter().find(is_whole) {
            Some(end) if (start..=end).contains(&at) => return Some(start..end),
            Some(end) => end + len,
            None => start,
        };
    }
    None
}

fn in_markdown(line: &str, at: usize) -> Option<(Range<usize>, PathKind)> {
    if let Some(code) = code_span(line, at) {
        // `isRelativePathLike`.
        let content = &line[code.clone()];
        let name = content.rsplit('/').next().unwrap_or_default();
        let is_path = content.contains('/') || name.rfind('.').is_some_and(|dot| dot + 1 < name.len());
        let is_other = content.starts_with('/') || content.contains(char::is_whitespace) || content.contains("://");
        return (is_path && !is_other).then_some((code, PathKind::Code));
    }
    for (end, _) in line[..at].rmatch_indices("](") {
        let start = end + 2 + line[end + 2..].len() - line[end + 2..].trim_start().len();
        let range = destination(line, start.min(at));
        if (range.start..=range.end).contains(&at)
            && let Some(picture) = is_picture(line, end)
        {
            let kind = if picture { PathKind::Image } else { PathKind::Link };
            return Some((path_in(line, range, at)?, kind));
        }
    }
    // `[name]: destination`.
    let label = line.trim_start_matches(' ');
    if line.len() - label.len() <= 3
        && label.starts_with('[')
        && let Some(colon) = line.find("]:").map(|end| end + 1).filter(|colon| *colon < at)
    {
        let start = colon + 1 + line[colon + 1..].len() - line[colon + 1..].trim_start().len();
        let range = destination(line, start.min(at));
        return (range.start..=range.end).contains(&at).then(|| path_in(line, range, at)).flatten().map(|range| (range, PathKind::Link));
    }
    // `MarkdownAtPathLexer.PATH`.
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let is_part = |c: char| is_word(c) || matches!(c, '.' | '/' | '-');
    let start = line[..at].trim_end_matches(is_part).len();
    let sign = line[..start].strip_suffix('@').filter(|before| !before.ends_with(|c: char| is_word(c) || matches!(c, '@' | '[')));
    let end = line[at..].find(|c: char| !is_part(c)).map_or(line.len(), |len| at + len);
    if sign.is_some() {
        return (!line[start..].starts_with('/')).then_some((start..end, PathKind::Mention));
    }
    in_prose(&line[..at]).map(|start| (start..at, PathKind::Prose))
}

/// Whether a line starts as a heading, which it may just have become.
fn is_heading(line: &str) -> bool {
    let line = line.trim_start();
    line.starts_with('#') && line.trim_start_matches('#').starts_with(' ')
}

/// `findPathStart`.
fn in_prose(text: &str) -> Option<usize> {
    let starts = |start: &usize| {
        let previous = text[..*start].chars().next_back();
        previous.is_none_or(|previous| !previous.is_alphanumeric() && !matches!(previous, '_' | '-' | '.' | ':' | '/'))
    };
    let slashes = text.rmatch_indices('/').map(|(slash, _)| if text[..slash].ends_with('.') { slash - 1 } else { slash });
    slashes.into_iter().find(starts).filter(|start| !text[*start..].contains(char::is_whitespace))
}

/// The word that a place in a line of a shell script is in, if it is a path from the root, the home or a variable.
fn in_shell(line: &str, at: usize) -> Option<Range<usize>> {
    let mut start = 0;
    let mut quote = None;
    let mut characters = line[..at].char_indices();
    while let Some((i, c)) = characters.next() {
        match (c, quote) {
            ('\\', None | Some('"')) => drop(characters.next()),
            (c, Some(open)) if c == open => (start, quote) = (i + 1, None),
            (_, Some(_)) => {}
            ('"' | '\'', None) => (start, quote) = (i + 1, Some(c)),
            (c, None) if c.is_whitespace() || matches!(c, '=' | ';' | '|' | '&' | '(' | ')' | '<' | '>' | '`' | ':') => start = i + 1,
            _ => {}
        }
    }
    if start > at {
        return None;
    }
    let word = &line[start..at];
    if !word.contains('/') || !word.starts_with(['/', '~', '$']) {
        return None;
    }
    // `calcDefaultIdentifierEnd`.
    let mut end = at;
    let mut characters = line[at..].chars().peekable();
    while let Some(c) = characters.next() {
        let is_escape = c == '\\' && characters.peek().is_some_and(|next| SHELL_SPECIAL.contains(*next));
        if !c.is_alphanumeric() && !matches!(c, '_' | '$' | '.' | '-' | '@') && !is_escape {
            break;
        }
        end += c.len_utf8() + if is_escape { characters.next().map_or(0, char::len_utf8) } else { 0 };
    }
    Some(start..end)
}

/// `ShStringUtil.ORIGIN_CHARS`: these have a backslash before them in a shell's word.
pub const SHELL_SPECIAL: &str = " !\"#$&'()*,;<>=?[\\]^`{|}";

/// `url(…)` and `@import "…"` in a line of CSS.
fn in_css(line: &str, at: usize) -> Option<(Range<usize>, PathFiles)> {
    let unquoted = |start: usize, end: &str| {
        let start = start + line[start..at].len() - line[start..at].trim_start().len();
        let quote = line[start..].chars().next().filter(|quote| matches!(quote, '"' | '\''));
        let start = start + quote.map_or(0, char::len_utf8);
        let end =
            line.get(start..)?.find(|c| quote.map_or_else(|| end.contains(c), |quote| c == quote)).map_or(line.len(), |len| start + len);
        (start..=end).contains(&at).then_some(start..end)
    };
    if let Some(url) = line[..at].rfind("url(").and_then(|url| unquoted(url + 4, ")")) {
        return Some((path_in(line, url, at)?, PathFiles::Any));
    }
    let import = line[..at].rfind("@import")?;
    let name = unquoted(import + 7, " ;").filter(|name| line[..name.start].ends_with(['"', '\'']))?;
    Some((path_in(line, name, at)?, PathFiles::Of("css")))
}

/// What is between the quotes of a string that has both.
fn between_quotes(text: &str) -> Option<Range<usize>> {
    let open = text
        .find(['"', '\'', '`'])
        .filter(|open| text[..*open].chars().all(|c| c.is_ascii_alphabetic() || matches!(c, '#' | '@' | '$')))?;
    let quote = text[open..].chars().next()?;
    let run = text[open..].chars().take_while(|c| *c == quote).count();
    let run = if run == 2 || run == 1 { 1 } else { 3 };
    let end = text.trim_end_matches('#');
    let close = end.len().checked_sub(run)?;
    (close >= open + run && end.get(close..)?.chars().all(|c| c == quote)).then_some(open + run..close)
}

/// Languages in which single quotes are around one character.
fn has_characters(language: &str) -> bool {
    matches!(language, "rust" | "c" | "cpp" | "java" | "go" | "c_sharp" | "kotlin")
}

/// A part of a text around a place, and where it starts.
struct Around {
    text: String,
    start: usize,
    at: usize,
}

impl Around {
    fn new(rope: &Rope, range: Range<usize>, at: usize) -> Self {
        let boundary = |byte: usize| rope.char_to_byte(rope.byte_to_char(byte.min(rope.len_bytes())));
        let (start, end) = (boundary(range.start), boundary(range.end));
        Self { text: rope.byte_slice(start..end.max(start)).to_string(), start, at: at - start }
    }

    fn nearby(rope: &Rope, at: usize) -> Self {
        Self::new(rope, at.saturating_sub(REACH)..at + REACH, at)
    }

    /// The line of the place, as far as it is near.
    fn line(rope: &Rope, at: usize) -> Self {
        let line = rope.byte_to_line(at);
        let (start, end) = (rope.line_to_byte(line), rope.line_to_byte(line + 1));
        let mut around = Self::new(rope, start.max(at.saturating_sub(REACH))..end.min(at + REACH), at);
        let len = around.text.trim_end_matches(['\n', '\r']).len();
        around.text.truncate(len.max(around.at));
        around
    }

    fn place(&self, range: Range<usize>, kind: PathKind, files: PathFiles) -> PathPlace {
        PathPlace { range: self.start + range.start..self.start + range.end, kind, files }
    }
}

impl Syntax {
    /// The path of a file that is or can be written at a byte, if the text there is for one.
    pub fn path_at(&self, rope: &Rope, at: usize) -> Option<PathPlace> {
        // The innermost language there, and what the place is in, in each.
        let near = at.saturating_sub(1)..(at + 1).min(rope.len_bytes());
        let mut language = self.language().name;
        let (mut in_comment, mut in_code_block, mut in_paragraph) = (false, false, true);
        let mut string = None;
        let mut look = |name: &'static str, tree: &Tree| {
            let root = tree.root_node();
            // The whole text's tree comes first, embedded ones only where they are.
            let range = tree.included_ranges().iter().any(|range| range.start_byte <= at && at <= range.end_byte);
            if name != self.language().name && !range {
                return;
            }
            let leaf = root.descendant_for_byte_range(at.max(root.start_byte()).min(root.end_byte()), at.min(root.end_byte()));
            for node in std::iter::successors(leaf, |node: &Node| node.parent()) {
                in_code_block |= matches!(node.kind(), "fenced_code_block" | "indented_code_block");
                in_paragraph &= !node.kind().contains("heading") && !matches!(node.kind(), "pipe_table" | "html_block");
            }
            // Markdown's texts and its blocks of HTML are read with the line around them.
            if !matches!(name, "markdown_inline" | "html") {
                language = name;
            }
            let mut literals = Vec::new();
            collect(root, &near, &mut literals);
            in_comment |= literals.iter().any(|(range, literal)| {
                // The end of a line is still in its comment.
                // The tree may be from before a deletion.
                let byte = |back: usize| range.end.checked_sub(back).and_then(|at| rope.get_byte(at));
                let goes_on = || !matches!((byte(2), byte(1)), (Some(b'*'), Some(b'/')) | (Some(b'-'), Some(b'>')));
                *literal == Literal::Comment && range.start < at && (at < range.end || at == range.end && goes_on())
            });
            let holds = |(range, literal): &(Range<usize>, Literal)| *literal == Literal::String && range.start < at && at < range.end;
            if let Some((range, _)) = literals.into_iter().find(holds) {
                string = Some((name, range));
            }
        };
        // The tree from before the last edits still tells what is around.
        match self.tree().filter(|_| !self.is_parsed()) {
            Some(old) => look(self.language().name, old),
            None => for_each_tree_in(self, rope, &near, look),
        }
        if in_comment {
            return None;
        }
        match language {
            "html" => {
                let around = Around::nearby(rope, at);
                let place = in_html(&around.text, around.at)?;
                Some(around.place(place.range, place.kind, place.files))
            }
            "xml" => {
                let around = Around::nearby(rope, at);
                let place = in_xml(&around.text, around.at)?;
                Some(around.place(place.range, place.kind, place.files))
            }
            "markdown" if in_code_block => None,
            "markdown" => {
                let around = Around::line(rope, at);
                let found = in_markdown(&around.text, around.at);
                in_paragraph &= !is_heading(&around.text);
                if let Some((range, kind)) = found.filter(|(_, kind)| *kind != PathKind::Prose || in_paragraph) {
                    let files = if kind == PathKind::Image { PathFiles::Images } else { PathFiles::Any };
                    return Some(around.place(range, kind, files));
                }
                let place = in_html(&around.text, around.at)?;
                Some(around.place(place.range, place.kind, place.files))
            }
            "bash" => {
                let around = Around::line(rope, at);
                Some(around.place(in_shell(&around.text, around.at)?, PathKind::Shell, PathFiles::Any))
            }
            "css" => {
                let around = Around::line(rope, at);
                let (range, files) = in_css(&around.text, around.at)?;
                Some(around.place(range, PathKind::Address, files))
            }
            _ => {
                let (language, range) = string.filter(|(_, range)| range.len() <= LONGEST_STRING && range.end <= rope.len_bytes())?;
                let around = Around::new(rope, range.clone(), at);
                if language == "json" {
                    let before = Around::line(rope, range.start);
                    let key = before.text[..before.at].trim_end().strip_suffix(':')?;
                    key.trim_end().ends_with("\"$schema\"").then_some(())?;
                }
                let content = between_quotes(&around.text)?;
                let is_character = around.text[..content.start].ends_with('\'') && has_characters(language);
                let written = &around.text[content.clone()];
                let is_other = written.contains(['\n', '\\', '$', '{', '}', '*']) || is_character;
                if is_other || !(content.start..=content.end).contains(&around.at) {
                    return None;
                }
                Some(around.place(path_in(&around.text, content, around.at)?, PathKind::Text, PathFiles::Any))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::PathFiles::*;
    use super::PathKind::*;
    use super::*;
    use crate::Language;

    /// The path at the `|` of a text, with its kind and files.
    fn path(file: &str, text: &str) -> Option<(String, PathKind, PathFiles)> {
        let at = text.find('|').unwrap();
        let rope = Rope::from_str(&text.replacen('|', "", 1));
        let syntax = Syntax::new(Language::for_path(Path::new(file)).unwrap());
        assert!(syntax.parse(&rope, None));
        let place = syntax.path_at(&rope, at)?;
        assert!(place.range.start <= at && at <= place.range.end, "{text}");
        Some((rope.byte_slice(place.range).to_string(), place.kind, place.files))
    }

    fn check(file: &str, cases: &[(&str, Option<(&str, PathKind, PathFiles)>)]) {
        for (text, expected) in cases {
            let expected = expected.map(|(path, kind, files)| (path.to_owned(), kind, files));
            assert_eq!(path(file, text), expected, "{file}: {text}");
        }
    }

    #[test]
    fn in_attributes() {
        let any = |path| Some((path, Address, Any));
        check(
            "a.html",
            &[
                ("<a href=\"|\"></a>", any("")),
                ("<p>é</p><a class=b href='img/|a.png#x'>", any("img/a.png")),
                ("<a href=\"a.html#|\">", None),
                ("<a href=\"a.html?b=|\">", None),
                ("<a href=\" |\">", any("")),
                ("<a href=im|g>", any("img")),
                ("<a href=|></a>", any("")),
                ("<a title=\"<b>\" href=\"a|\">", any("a")),
                ("<a href=\"im|", any("im")),
                ("<a href=\"im|>text</a> <b class=\"c\">", any("im")),
                ("<a href=\"http://a|\">", None),
                ("<a href=\"mailto:|\">", None),
                ("<a href=\"//host/|\">", None),
                ("<a title=\"|\">", None),
                ("<A\n  HREF=\"|\">", any("")),
                ("<img src=\"|\">", Some(("", Address, Images))),
                ("<img alt=\"|\">", None),
                ("<img srcset=\"a.png 1x, im|g/b.png 2x\">", Some(("img/b.png", Listed, Images))),
                ("<img srcset=\"a.png |1x\">", None),
                ("<link rel=\"stylesheet\" href=\"|\">", Some(("", Address, Of("css")))),
                ("<link href=\"|\" rel=\"shortcut icon\">", Some(("", Address, Images))),
                ("<script src=\"|\"></script>", any("")),
                ("<script type=\"module\" src=\"|\"></script>", Some(("", Address, Of("javascript")))),
                ("<input src=\"|\">", None),
                ("<input type=\"image\" src=\"|\">", any("")),
                ("<body background=\"|\">", any("")),
                ("<!-- <a href=\"|\"> -->", None),
                ("<p>|</p>", None),
                ("<style>a { background: url(im|g/a.png) }</style>", any("img/a.png")),
                ("<style>@import \"|\";</style>", Some(("", Address, Of("css")))),
            ],
        );
        check(
            "a.xml",
            &[("<xi:include href=\"a|\"/>", any("a")), ("<xs:import schemaLocation=\"|\"/>", any("")), ("<a href=\"|\"/>", None)],
        );
    }

    #[test]
    fn in_links() {
        let link = |path| Some((path, Link, Any));
        let mention = |path| Some((path, Mention, Any));
        let code = |path| Some((path, Code, Any));
        let prose = |path| Some((path, Prose, Any));
        check(
            "a.md",
            &[
                ("[a](|)\n", link("")),
                ("é [a](img/|a.png \"title\") b\n", link("img/a.png")),
                ("[a](<b c/|d>)\n", link("b c/d")),
                ("[a](a\\(b|\\).txt)\n", link("a\\(b\\).txt")),
                ("[a](b(c)|d)\n", link("b(c)d")),
                ("[a](b.md#|)\n", None),
                ("[a](https://b|)\n", None),
                ("[a](b) |\n", None),
                ("![a](|)\n", Some(("", Image, Images))),
                ("[![a](|)](b)\n", Some(("", Image, Images))),
                ("[![a](b)](|)\n", link("")),
                ("[a]: |\n", link("")),
                ("[a]: img/|a.png\n", link("img/a.png")),
                ("see `./|` there\n", code("./")),
                ("`img/a|b`\n", code("img/ab")),
                ("`im|`\n", None),
                ("`a.md|`\n", code("a.md")),
                ("`/a|`\n", None),
                ("`a b/|`\n", None),
                ("@|\n", mention("")),
                ("see @docs/|a.md, too\n", mention("docs/a.md")),
                ("a@b|\n", None),
                ("im|\n", None),
                ("see /pa|ths there\n", prose("/pa")),
                ("(./docs/|)\n", prose("./docs/")),
                ("and/or|\n", None),
                ("see /a b|\n", None),
                ("https://a|\n", None),
                ("# see /a|\n", None),
                ("<img src=\"|\">\n", Some(("", Address, Images))),
                ("```\n[a](|)\n```\n", None),
            ],
        );
    }

    /// What was around before the last edit still counts.
    #[test]
    fn in_a_text_that_has_changed() {
        let after = |file: &str, text: &str, inserted: &str| {
            let at = text.find('|').unwrap();
            let text = text.replacen('|', "", 1);
            let mut rope = Rope::from_str(&text);
            let mut syntax = Syntax::new(Language::for_path(Path::new(file)).unwrap());
            assert!(syntax.parse(&rope, None));
            syntax.edit(&rope, at..at, inserted);
            rope.insert(rope.byte_to_char(at), inserted);
            syntax.path_at(&rope, at + inserted.len()).map(|place| rope.byte_slice(place.range).to_string())
        };
        assert_eq!(after("a.md", "```\nsee |\n```\n", "/"), None);
        assert_eq!(after("a.md", "see |\n", "/"), Some("/".to_owned()));
        assert_eq!(after("a.md", "# |\n", "/"), None);
        assert_eq!(after("a.html", "<!-- <a href=\"|\"> -->", "/"), None);
        assert_eq!(after("a.html", "<a href=\"img|\">", "/"), Some("img/".to_owned()));
        assert_eq!(after("a.rs", "fn a() { b(\"src|\"); }", "/"), Some("src/".to_owned()));
        // The comment that the tree still has is gone.
        let rope = Rope::from_str("/* a */ x");
        let mut syntax = Syntax::new(Language::for_path(Path::new("a.rs")).unwrap());
        assert!(syntax.parse(&rope, None));
        syntax.edit(&rope, 0..rope.len_bytes(), "x");
        assert!(syntax.path_at(&Rope::from_str("x"), 1).is_none());
        // An open quote before a character of several bytes.
        assert_eq!(between_quotes("'é"), None);
    }

    #[test]
    fn in_strings_and_words() {
        let string = |path| Some((path, Text, Any));
        check(
            "a.rs",
            &[
                ("fn a() { b(\"|\"); }", string("")),
                ("fn a() { b(\"src/|a.rs\"); }", string("src/a.rs")),
                ("fn a() { b(r#\"a|\"#); }", string("a")),
                ("fn a() { b('|a'); }", None),
                ("fn a() { b(\"http://|\"); }", None),
                ("fn a() { b(\"a\\n|\"); }", None),
                ("fn a() { b|(\"\"); }", None),
                ("// \"|\"\n", None),
            ],
        );
        check("a.py", &[("open('a|')", string("a")), ("open('''|''')", string("")), ("open(f'{a}/|')", None)]);
        check("a.json", &[("{\"$schema\": \"|\"}", string("")), ("{\"a\": \"|\"}", None), ("{\"|\": 1}", None)]);
        let word = |path| Some((path, Shell, Any));
        check(
            "a.sh",
            &[
                ("cat /us|\n", word("/us")),
                ("cat /a\\ b/|c.d e\n", word("/a\\ b/c.d")),
                ("A=/|\n", word("/")),
                ("cat \"/us|r\"\n", word("/usr")),
                ("cat ~/|\n", word("~/")),
                ("cat $HOME/|\n", word("$HOME/")),
                ("cat img/|\n", None),
                ("# /|\n", None),
            ],
        );
    }
}
