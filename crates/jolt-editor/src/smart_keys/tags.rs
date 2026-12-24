// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community, for HTML, XML and JSX:
// - xml/xml-common/src/com/intellij/codeInsight/editorActions/XmlEqTypedHandler.java
// - xml/xml-common/src/com/intellij/codeInsight/editorActions/XmlGtTypedHandler.java
// - xml/xml-common/src/com/intellij/codeInsight/editorActions/XmlPiTypedHandler.java
// - xml/xml-common/src/com/intellij/codeInsight/editorActions/XmlQuoteHandler.java
// - xml/xml-common/src/com/intellij/codeInsight/editorActions/XmlSlashTypedHandler.java

//! What typing does in tags: `>` and `</` write the end tag, `/` ends a tag, `=` brings quotes.

use std::ops::Range;

use jolt_syntax::Tags;

use super::{Code, Edit, is_quote};
use crate::Document;
use crate::statement_moving::PARSE_BUDGET;

/// How far back a tag's start is looked for in code before it is parsed.
const TAG_REACH: usize = 10_000;

fn tags(document: &Document) -> Option<Tags> {
    document.syntax()?.tags(document.rope())
}

impl Code<'_> {
    /// Whether a place is in the text or a tag of HTML or XML, not in a script or style.
    pub(super) fn is_in_markup(&self, place: usize) -> bool {
        self.document.syntax().is_some_and(|syntax| {
            let byte = self.document.rope().char_to_byte(place);
            syntax.language().is_markup() && !syntax.scripts().iter().any(|script| script.start <= byte && byte <= script.end)
        })
    }

    /// The document and its tags once `text` is typed at a place.
    fn supposed(&self, range: Range<usize>, text: &str) -> Option<Tags> {
        let mut after = self.document.clone();
        after.replace(range.start, range.end, text);
        let is_markup = after.syntax()?.language().is_markup();
        // Those are read without the tree.
        if !is_markup && !after.parse(Some(PARSE_BUDGET)) {
            return None;
        }
        tags(&after)
    }

    /// Whether there may be a tag before a place in code.
    fn may_be_in_tag(&self, place: usize) -> bool {
        let mut before = self.document.rope().chars_at(place).reversed().take(TAG_REACH);
        let mut last = '>';
        before.any(|c| {
            let is_start = c == '<' && (last.is_alphabetic() || matches!(last, '>' | '_' | '/'));
            last = c;
            is_start
        })
    }

    /// What `>`, `/`, `=`, `?` and quotes do in tags. The caret is alone.
    pub(super) fn typed_in_tags(&self, caret: usize, character: char) -> Option<Edit> {
        let language = self.document.syntax()?.language();
        if !language.has_tags() || !language.is_markup() && !self.may_be_in_tag(caret) {
            return None;
        }
        let over = || Some(Edit::new(caret..caret, String::new(), 1));
        let byte = self.document.rope().char_to_byte(caret);
        match character {
            '>' => {
                let tags = tags(self.document)?;
                let is_in_other = tags.others.iter().any(|other| other.start < byte && byte < other.end);
                if is_in_other {
                    return None;
                }
                let next = self.at(caret);
                let ends_here = |part: &&jolt_syntax::TagPart| part.is_ended && part.range.end == byte + 1;
                if next == Some('>') && tags.parts.iter().filter(ends_here).any(|part| part.has_between(byte)) {
                    return over();
                }
                // It came with the slash.
                if self.before(caret) == Some('>')
                    && next.is_none_or(char::is_whitespace)
                    && tags.parts.iter().any(|part| part.is_whole && part.range.end == byte)
                    && self.before(caret - 1) == Some('/')
                {
                    return Some(Edit::new(caret..caret, String::new(), 0));
                }
                self.end_tag(caret)
            }
            '/' => self.slash(caret),
            '=' if self.settings.tags.quotes && language.is_markup() => {
                let tags = tags(self.document)?;
                let part = tags.parts.iter().find(|part| part.has_between(byte) && !part.is_end)?;
                let is_name = |c: char| !c.is_whitespace() && !matches!(c, '"' | '\'' | '=' | '/' | '<' | '>');
                let has_value = self.at(self.skip_blanks(caret)) == Some('=');
                let is_attribute = byte > part.name_range.end && self.before(caret).is_some_and(is_name) && !has_value;
                is_attribute.then(|| Edit { quotes: true, ..Edit::new(caret..caret, "=\"\"".into(), 2) })
            }
            '?' if language.name == "xml" && self.before(caret) == Some('<') => {
                let rest = self.document.text(caret, self.document.len_chars());
                (!rest.contains("?>")).then(|| Edit::new(caret..caret, "? ?>".into(), 1))
            }
            _ if is_quote(character) && language.is_markup() => {
                let tags = tags(self.document)?;
                let part = tags.parts.iter().find(|part| !part.is_end && part.range.start < byte && byte <= part.range.end)?;
                if let Some(value) = part.values.iter().find(|value| value.start < byte && byte < value.end) {
                    let closes = value.end == byte + 1 && self.at(caret) == Some(character);
                    let opens = self.at(self.document.rope().byte_to_char(value.start)) == Some(character);
                    return if closes && opens { over() } else { None };
                }
                let starts = self.settings.pair_quotes && character != '`' && self.before(caret) == Some('=');
                let is_free = self.at(caret).is_none_or(|next| next.is_whitespace() || matches!(next, '>' | '/'));
                (starts && is_free).then(|| Edit { closes: true, ..Edit::new(caret..caret, character.to_string().repeat(2), 1) })
            }
            _ => None,
        }
    }

    /// `XmlGtTypedHandler`: the end tag for the start tag that `>` at a place ends.
    fn end_tag(&self, caret: usize) -> Option<Edit> {
        if !self.settings.tags.end_tags || matches!(self.before(caret), Some('/' | '=' | '-') | None) {
            return None;
        }
        let tags = self.supposed(caret..caret, ">")?;
        let byte = self.document.rope().char_to_byte(caret);
        let part = tags.parts.iter().find(|part| part.is_ended && part.range.end == byte + 1 && !part.is_end && !part.is_whole)?;
        // Another `>` was there already.
        let rest = self.document.text(caret, self.document.len_chars().min(caret + TAG_REACH));
        if self.document.syntax()?.language().is_markup() && rest.find('>').is_some_and(|end| !rest[..end].contains('<')) {
            return None;
        }
        // `hasBalance`.
        let lacks_end = |part: &jolt_syntax::TagPart| part.pair.is_none();
        let is_open = lacks_end(part) || tags.around(part.range.start).any(|outer| outer.name == part.name && lacks_end(outer));
        is_open.then(|| Edit::new(caret..caret, format!("></{}>", part.name), 1))
    }

    /// `XmlSlashTypedHandler`.
    fn slash(&self, caret: usize) -> Option<Edit> {
        let rope = self.document.rope();
        let byte = rope.char_to_byte(caret);
        let is_html = self.language() == "html";
        let tags = tags(self.document)?;
        if tags.others.iter().any(|other| other.start < byte && byte < other.end) || self.is_in_literal(caret) {
            return None;
        }
        if self.before(caret) == Some('<') {
            match self.at(caret) {
                Some('/') if tags.parts.iter().any(|part| part.is_end && part.range.start + 1 == byte) => {
                    return Some(Edit::new(caret..caret, String::new(), 1));
                }
                Some(next) if next.is_alphanumeric() || matches!(next, '_' | '!' | '?') => return None,
                _ => {}
            }
            let without = self.supposed(caret - 1..caret, "")?;
            let element = without.around(byte - 1).next_back()?;
            if element.pair.is_some() {
                // Not to end the text's element before its end.
                let is_text = is_html && self.is_in_text(caret);
                let is_ended = self.at(self.skip_blanks_and_breaks(caret)) == Some('>');
                return (is_text && !is_ended).then(|| Edit::new(caret..caret, "/>".into(), 1));
            }
            if !self.settings.tags.close_tags {
                return None;
            }
            let start = self.line_start(caret);
            let text = format!("</{}>", element.name);
            // `autoIndent`.
            if self.skip_blanks_back(caret - 1) == start {
                let text = self.line_indent(rope.byte_to_char(element.range.start)) + &text;
                let length = text.chars().count();
                return Some(Edit::new(start..caret, text, length));
            }
            let length = text.chars().count();
            return Some(Edit::new(caret - 1..caret, text, length));
        }
        let part = tags.parts.iter().find(|part| part.has_between(byte) && !part.is_end);
        if let Some(part) = part.filter(|part| part.is_ended) {
            if part.is_whole && self.at(caret) == Some('/') && part.range.end == byte + 2 {
                return Some(Edit::new(caret..caret, String::new(), 1));
            }
            // The end tag right after it goes.
            let end = tags.parts.get(part.pair?).filter(|end| part.range.end == byte + 1 && end.range.start == part.range.end)?;
            return Some(Edit::new(caret..rope.byte_to_char(end.range.end), "/>".into(), 1));
        }
        if !self.settings.tags.close_tags || matches!(self.before(caret), Some('=' | '/') | None) {
            return None;
        }
        let ends = self.supposed(caret..caret, "/>")?;
        let is_tag = ends.parts.iter().any(|part| part.is_whole && part.is_ended && part.range.end == byte + 2 && !part.name.is_empty());
        let is_value = part.is_some_and(|part| part.values.iter().any(|value| value.end == byte && self.before(caret) == Some('=')));
        (is_tag && !is_value).then(|| Edit::new(caret..caret, "/>".into(), 2))
    }

    fn skip_blanks_and_breaks(&self, place: usize) -> usize {
        place + self.document.rope().chars_at(place).take_while(|c| c.is_whitespace()).count()
    }
}
