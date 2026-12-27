// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/usageView/src/com/intellij/usages/ChunkExtractor.java
// - platform/usageView/src/com/intellij/usages/TextChunk.java

//! A usage's text as the lists of usages show it, in the colors of its highlighting.

use std::time::Duration;

use gpui::{App, Hsla};
use jolt_editor::Document;
use jolt_ui::ActiveTheme as _;
use jolt_ui::colored_text::Fragment;

/// How long a file's syntax tree may take for its usages' colors, and to tell comments and
/// strings.
const PARSE_BUDGET: Duration = Duration::from_millis(500);

/// Makes the text's syntax tree. The limit leaves out loading the language, which happens once:
/// [`Document::parse`] with a limit does nothing until then.
pub(crate) fn parse(doc: &Document) {
    if let Some(syntax) = doc.syntax() {
        syntax.language().prepare();
    }
    doc.parse(Some(PARSE_BUDGET));
}

/// A part of a usage's text (`TextChunk`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Chunk {
    pub text: String,
    /// Whether the part is in the usage itself, which IntelliJ marks by making it bold.
    pub matched: bool,
    /// What the highlighting takes it for.
    pub keys: jolt_syntax::Keys,
}

/// A usage's text (`UsagePresentation.getText`), without its line number.
pub(crate) type Snippet = Vec<Chunk>;

/// The parts of a usage's text in their colors, and whether each is in the usage; all in `forced`
/// if given, as a selected row's are. Only the colors are the highlighting's
/// (`TextChunk.getSimpleAttributesIgnoreBackground`, `originalAttrs.setFontType(Font.PLAIN)`).
pub(crate) fn fragments<'a>(snippet: &'a [Chunk], forced: Option<Hsla>, cx: &'a App) -> impl Iterator<Item = (Fragment, bool)> + 'a {
    // `UsageTreeColorsScheme`.
    let scheme = cx.theme().popup_scheme();
    let plain = jolt_ui::hsla(scheme.default_foreground());
    snippet.iter().map(move |chunk| {
        let color = forced.unwrap_or_else(|| {
            let attributes = chunk.keys.iter().find_map(|key| scheme.attributes(key));
            attributes.and_then(|attributes| attributes.foreground).map_or(plain, jolt_ui::hsla)
        });
        (Fragment::new(chunk.text.clone(), color), chunk.matched)
    })
}

/// `ChunkExtractor.MAX_LINE_LENGTH_TO_SHOW` and the room shown around a usage on a longer line.
const MAX_LINE_LENGTH_TO_SHOW: usize = 200;
const OFFSET_BEFORE_TO_SHOW_WHEN_LONG_LINE: usize = 40;
const OFFSET_AFTER_TO_SHOW_WHEN_LONG_LINE: usize = 100;

/// `ChunkExtractor.extractChunks`: the usage's line, or on a line over 200 characters 40 before
/// the usage and 100 after it, widened to the words at the ends when the usage starts and ends
/// with identifier characters; the leading whitespace left out (`isBeginning`). The line's
/// further matches in that text are marked too (`processIntersectingRange`). The text has colors if the
/// document's syntax tree has been made.
pub(crate) fn extract(doc: &Document, line: usize, matches: &[(usize, usize)]) -> Snippet {
    let (start, end) = matches[0];
    let base = doc.char_index(line, 0);
    let length = doc.line_len(line);
    let a = start.saturating_sub(base).min(length);
    let b = end.saturating_sub(base).min(length).max(a);
    let (mut from, mut to) = (0, length);
    if length > MAX_LINE_LENGTH_TO_SHOW {
        from = a.saturating_sub(OFFSET_BEFORE_TO_SHOW_WHEN_LONG_LINE);
        to = (b + OFFSET_AFTER_TO_SHOW_WHEN_LONG_LINE).min(length);
        // `StringUtil.isJavaIdentifierStart`.
        let identifier = |at: usize| doc.char_at(line, at).is_some_and(|c| c.is_alphabetic() || c == '_' || c == '$');
        if b > a && identifier(a) && identifier(b - 1) {
            while to < length && identifier(to - 1) {
                to += 1;
            }
            while from > 0 && identifier(from) {
                from -= 1;
            }
            if from != 0 {
                from += 1;
            }
            if to != length {
                to -= 1;
            }
        }
    }
    while from < a && doc.char_at(line, from).is_some_and(char::is_whitespace) {
        from += 1;
    }
    let to = to.max(b);
    let highlights = doc.highlights(base + from..base + to);
    let mut spans = highlights.iter().map(|span| (span.range.start.saturating_sub(base)..span.range.end - base, span.keys)).peekable();
    let mut chunks = Snippet::new();
    let mut chunk = |mut x: usize, y: usize, matched: bool| {
        let mut push = |x: usize, y: usize, keys: jolt_syntax::Keys| {
            if x < y {
                chunks.push(Chunk { text: doc.line_slice(line, x, y), matched, keys });
            }
        };
        while x < y {
            while spans.next_if(|(range, _)| range.end <= x).is_some() {}
            match spans.peek() {
                Some((range, keys)) if range.start < y => {
                    push(x, range.start, &[]);
                    let end = range.end.min(y);
                    push(x.max(range.start), end, keys);
                    x = end;
                }
                _ => {
                    push(x, y, &[]);
                    x = y;
                }
            }
        }
    };
    for &(start, end) in matches {
        let (a, b) = (start.saturating_sub(base).clamp(from, to), end.saturating_sub(base).min(to));
        chunk(from, a, false);
        chunk(a, b, true);
        from = b.max(a);
    }
    chunk(from, to, false);
    chunks
}

#[cfg(test)]
pub(crate) fn marked(snippet: &[Chunk]) -> Vec<(&str, bool)> {
    snippet.iter().map(|chunk| (chunk.text.as_str(), chunk.matched)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_text_skips_indent_and_cuts_long_lines_around_the_match() {
        let doc = Document::from_text("    let x = 1;");
        let owned = |chunks: &[(&str, bool)]| chunks.iter().map(|(text, matched)| (text.to_string(), *matched)).collect::<Vec<_>>();
        let chunks = |doc: &Document, matches: &[(usize, usize)]| owned(&marked(&extract(doc, 0, matches)));
        assert_eq!(chunks(&doc, &[(8, 9)]), owned(&[("let ", false), ("x", true), (" = 1;", false)]));
        // Two matches of a line in one row.
        assert_eq!(chunks(&doc, &[(4, 7), (12, 13)]), owned(&[("let", true), (" x = ", false), ("1", true), (";", false)]));
        // Over 200 characters: 40 before the match and 100 after, widened to whole words at both
        // ends when the match starts and ends with identifier characters.
        let line = format!("{}needle{}", "word ".repeat(50), " tail".repeat(40));
        let doc = Document::from_text(&line);
        // 100 after is the end of a "tail".
        assert_eq!(chunks(&doc, &[(250, 256)]), owned(&[(&line[210..250], false), ("needle", true), (&line[256..356], false)]));
        // 100 after ends inside a word, which is taken whole, without the blank after it.
        let line = format!("{}needles{}", "word ".repeat(50), " long ending".repeat(20));
        let doc = Document::from_text(&line);
        let found = chunks(&doc, &[(250, 257)]);
        assert!(found[2].0.ends_with("ending long") && found[2].0.len() == 101, "{:?}", found[2]);
    }

    #[test]
    fn highlighting_splits_the_text_without_losing_any() {
        let mut doc = Document::from_text("let a = \"xax\"; // a");
        doc.set_language(std::path::Path::new("a.rs"));
        parse(&doc);
        let chunks = extract(&doc, 0, &[(10, 11)]);
        let text: String = chunks.iter().map(|chunk| chunk.text.as_str()).collect();
        assert_eq!(text, doc.line_slice(0, 0, doc.line_len(0)));
        let at = chunks.iter().position(|chunk| chunk.matched).unwrap();
        assert_eq!(chunks[at].text, "a");
        assert!(jolt_syntax::is_string(chunks[at].keys));
        assert!(jolt_syntax::is_comment(chunks.last().unwrap().keys));
    }
}
