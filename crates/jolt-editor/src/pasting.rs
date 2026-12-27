// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/PasteHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/DefaultTypingActionsExtension.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorCopyPasteHelperImpl.java

//! What pasting puts into the text: the lines indented to where they go.

use std::ops::Range;

use crate::SmartKeysSettings;
use crate::document::Document;
use crate::smart_keys::{Code, Edit, with_commas};

/// How long to wait for the pasted text's strings and comments.
const PARSE_BUDGET: std::time::Duration = std::time::Duration::from_millis(50);

fn is_blank(c: char) -> bool {
    matches!(c, ' ' | '\t')
}

fn blanks(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches(is_blank).len()]
}

/// `convertLineSeparators`.
fn normalized(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Pasting `text` over `selection`; the caret goes after it. `raw` is how a string it was copied from has it.
pub(crate) fn paste(document: &Document, selection: Range<usize>, text: &str, raw: Option<&str>, settings: SmartKeysSettings) -> Edit {
    with_commas(document, pasted(document, selection, text, raw, settings), settings)
}

fn pasted(document: &Document, selection: Range<usize>, text: &str, raw: Option<&str>, settings: SmartKeysSettings) -> Edit {
    let text = normalized(text);
    let plain = |text: String| {
        let caret = text.chars().count();
        Edit::new(selection.clone(), text, caret)
    };
    if text.trim_matches([' ', '\t', '\n']).is_empty() {
        return plain(text);
    }
    if document.syntax().is_none() {
        return plain(indent_plain(document, &selection, &text));
    }
    let code = Code::new(document, selection.clone(), settings);
    if code.is_markdown() {
        return code.pasted_in_markdown(&selection, &text);
    }
    if let Some(text) = code.pasted_in_comment(selection.start, &text) {
        return plain(text);
    }
    if code.is_yaml() {
        return code.pasted_in_yaml(&selection, &text);
    }
    if code.is_in_json_string(&selection) {
        return plain(escape(&text, '"'));
    }
    if let Some((quote, breaker)) = code.string_text(&selection) {
        return plain(match raw.filter(|raw| fits_string(raw, quote)) {
            Some(raw) => raw.to_owned(),
            None => escape_and_split(&text, quote, &breaker),
        });
    }
    if code.is_in_fixed_text(selection.start) {
        return plain(text);
    }
    indent_code(document, selection, &text, settings)
}

/// `StringUtil.escapeStringCharacters`, with the quote of the string.
fn escape(text: &str, quote: char) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\u{8}' => escaped.push_str("\\b"),
            '\t' => escaped.push_str("\\t"),
            '\n' => escaped.push_str("\\n"),
            '\u{c}' => escaped.push_str("\\f"),
            '\r' => escaped.push_str("\\r"),
            '\\' => escaped.push_str("\\\\"),
            c if c == quote => escaped.extend(['\\', c]),
            c => escaped.push(c),
        }
    }
    escaped
}

/// `unescapeStringCharacters`, for the escapes that languages share; others stay as they are. None if it has none.
pub(crate) fn unescape(text: &str) -> Option<String> {
    let mut unescaped = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            unescaped.push(c);
            continue;
        }
        match chars.next() {
            Some('b') => unescaped.push('\u{8}'),
            Some('t') => unescaped.push('\t'),
            Some('n') => unescaped.push('\n'),
            Some('f') => unescaped.push('\u{c}'),
            Some('r') => unescaped.push('\r'),
            Some(c @ ('"' | '\'' | '\\')) => unescaped.push(c),
            other => {
                unescaped.push('\\');
                unescaped.extend(other);
            }
        }
    }
    (unescaped != text).then_some(unescaped)
}

/// What the text of a JSON string stands for: also `\/` and `\u00e9` (`replaceUnicodeEscapeSequences`). None if it has no escapes.
pub(crate) fn unescape_json(text: &str) -> Option<String> {
    let mut plain = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('\\') {
        plain.push_str(&rest[..at]);
        let escape: String = rest[at..].chars().take(2).collect();
        // A character of two halves, or one.
        let half = |at: usize| rest.get(at..at + 6)?.strip_prefix("\\u").and_then(|code| u16::from_str_radix(code, 16).ok());
        let halves: Vec<u16> =
            if escape == "\\u" { [half(at), half(at + 6)].into_iter().map_while(|half| half).collect() } else { Vec::new() };
        let decoded = char::decode_utf16(halves.iter().copied()).next().and_then(Result::ok);
        let length = match decoded {
            Some(c) => {
                plain.push(c);
                6 * c.len_utf16()
            }
            None if escape == "\\/" => {
                plain.push('/');
                2
            }
            None => {
                plain.push_str(&unescape(&escape).unwrap_or_else(|| escape.clone()));
                escape.len()
            }
        };
        rest = &rest[at + length..];
    }
    plain.push_str(rest);
    (plain != text).then_some(plain)
}

/// `isSuitableForContext`: no quote or line break that isn't escaped.
fn fits_string(raw: &str, quote: char) -> bool {
    let mut escaped = false;
    raw.chars().all(|c| {
        let fits = escaped || c != quote && c != '\n';
        escaped = c == '\\' && !escaped;
        fits
    })
}

/// `escapeAndSplit`: each line in a string of its own.
fn escape_and_split(text: &str, quote: char, breaker: &str) -> String {
    let ends_line = text.ends_with('\n');
    let lines = text.strip_suffix('\n').unwrap_or(text).split('\n').map(|line| escape(line, quote)).collect::<Vec<_>>();
    lines.join(&format!("\\n{quote}{breaker}")) + if ends_line { "\\n" } else { "" }
}

/// `indentPlainTextBlock`: the lines after the first go below the place it starts at.
fn indent_plain(document: &Document, selection: &Range<usize>, text: &str) -> String {
    let (line, column) = document.position_of(selection.start);
    let column = crate::column::logical(document, crate::Position { line, column });
    let last_line = document.position_of(selection.end).0 + 1 == document.line_count();
    // The first line has text, and isn't the last of the file.
    let first = text.split('\n').next().unwrap_or_default();
    let blank = first.trim_start_matches(is_blank).is_empty() && text.contains('\n');
    if column == 0 || blank || !text.contains('\n') && last_line {
        return text.to_owned();
    }
    let indent = " ".repeat(column);
    let mut lines = text.split_inclusive('\n');
    let first = lines.next().unwrap_or_default().to_owned();
    lines.fold(first, |text, line| text + &indent + line)
}

/// The indentation the first line had where the text comes from, which it may have been copied without.
fn first_indent(lines: &[&str]) -> usize {
    let Some(first) = lines.iter().position(|line| !blanks(line).eq(*line)) else { return 0 };
    let own = blanks(lines[first]).chars().count();
    if own > 0 || first > 0 {
        return own;
    }
    let rest = || lines[1..].iter().filter(|line| !line.trim().is_empty());
    let Some(least) = rest().map(|line| blanks(line).chars().count()).min() else { return 0 };
    let level = rest().map(|line| blanks(line).chars().count() - least).filter(|step| *step > 0).min().unwrap_or(least.min(4));
    // Lines that all belong to the first one, with nothing that closes it.
    let closed = rest().any(|line| blanks(line).chars().count() == least && line.trim_start().starts_with([')', ']', '}']));
    let opens = lines[0].trim_end().ends_with(['(', '[', '{', ':']) && !closed;
    let continues = rest().next().is_some_and(|line| line.trim_start().starts_with('.'));
    if opens || continues { least.saturating_sub(level) } else { least }
}

/// `INDENT_EACH_LINE`, by the indentation the first line should have: the others keep theirs relative to it.
fn indent_code(document: &Document, selection: Range<usize>, text: &str, settings: SmartKeysSettings) -> Edit {
    let (line, column) = document.position_of(selection.start);
    let before = document.line(line).chars().take(column).collect::<String>();
    let own = blanks(&before).to_owned();
    let starts_line = own == before;
    let line_start = selection.start - column;

    let mut lines = text.split('\n').collect::<Vec<_>>();
    // The indentation of the line goes back before what follows the paste (`saveLastLineIndent`).
    let ends_line = lines.len() > 1 && lines.last().is_some_and(|last| last.trim_matches(is_blank).is_empty());
    if ends_line {
        lines.pop();
    }
    let Some(first) = lines.iter().position(|line| !line.trim().is_empty()) else { unreachable!("text that isn't blank") };
    let from = first_indent(&lines);

    // The text as pasted, to see what the lines are.
    let mut after = document.clone();
    after.replace(selection.start, selection.end, text);
    after.parse(Some(PARSE_BUDGET));
    let code = Code::new(&after, selection.start..selection.start + text.chars().count(), settings).styled_as(document);

    let own_line = starts_line || first > 0;
    let target = if own_line {
        let offset = selection.start + lines[..first].iter().map(|line| line.chars().count() + 1).sum::<usize>();
        code.indent_of_pasted(offset, &own)
    } else {
        own.clone()
    };
    let mut result = String::new();
    let mut offset = selection.start;
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            result.push('\n');
        }
        let in_literal = index > first && code.is_in_literal(offset);
        let rest = line.trim_start_matches(is_blank);
        if rest.is_empty() && index > 0 || index == 0 && !own_line || in_literal {
            result.push_str(line);
        } else if !rest.is_empty() {
            let had = blanks(line);
            result.push_str(&target);
            result.extend(had.chars().skip(if index == first { had.len() } else { from }));
            result.push_str(rest);
        }
        offset += line.chars().count() + 1;
    }
    let mut end = selection.end;
    if ends_line {
        result.push('\n');
        // What follows starts the line, and a line with nothing on it loses its blanks.
        let (last, column) = document.position_of(selection.end);
        let blanks = document.line(last).chars().skip(column).take_while(|c| is_blank(*c)).count();
        end += blanks;
        if column + blanks < document.line_len(last) {
            result.push_str(&own);
        }
    }
    let start = if starts_line { line_start } else { selection.start };
    let caret = result.chars().count();
    Edit::new(start..end, result, caret)
}

/// `insertEntireLineAboveCaret`: a line copied with nothing selected goes above the caret's, which stays in its line.
pub(crate) fn paste_line(document: &Document, caret: usize, text: &str, settings: SmartKeysSettings) -> Edit {
    let mut text = normalized(text);
    if !text.ends_with('\n') {
        text.push('\n');
    }
    let (line, column) = document.position_of(caret);
    let start = document.char_index(line, 0);
    let mut edit = pasted(document, start..start, &text, None, settings);
    // The line's own blanks stay.
    edit.range.end = start;
    edit.caret += column;
    with_commas(document, edit, settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(name: &str, text: &str) -> (Document, Range<usize>) {
        let start = text.find('|').unwrap();
        let end = text.rfind('|').unwrap();
        let mut document = Document::from_text(&text.replace('|', ""));
        document.set_language(std::path::Path::new(name));
        document.parse(None);
        (document, start..if end > start { end - 1 } else { start })
    }

    fn applied(document: &Document, edit: Edit) -> String {
        let mut text = document.text(0, document.len_chars()).chars().collect::<Vec<_>>();
        let caret = edit.range.start + edit.caret;
        text.splice(edit.range, edit.text.chars());
        text.insert(caret, '|');
        text.into_iter().collect()
    }

    fn pasted(name: &str, text: &str, paste: &str) -> String {
        let (document, selection) = document(name, text);
        applied(&document, super::paste(&document, selection, paste, None, SmartKeysSettings::default()))
    }

    #[test]
    fn plain_lines_go_below_the_first() {
        assert_eq!(pasted("a.txt", "on|e\nx", "two\nfour"), "ontwo\n  four|e\nx");
        assert_eq!(pasted("a.txt", "|one\nx", "two\nfour"), "two\nfour|one\nx");
        assert_eq!(pasted("a.txt", "on|e\nx", "\nfour"), "on\nfour|e\nx");
        assert_eq!(pasted("a.txt", "on|e\nx", "two\n"), "ontwo\n|e\nx");
        assert_eq!(pasted("a.txt", "a|b|c", "two"), "atwo|c");
    }

    #[test]
    fn code_is_indented_as_its_place() {
        let text = "fn f() {\n    if a {\n        |\n    }\n}\n";
        let expected = "fn f() {\n    if a {\n        while b {\n            c();\n        }|\n    }\n}\n";
        // Copied from another depth, with and without the first line's own indentation.
        assert_eq!(pasted("a.rs", text, "while b {\n    c();\n}"), expected);
        assert_eq!(pasted("a.rs", text, "while b {\n                c();\n            }"), expected);
        assert_eq!(pasted("a.rs", text, "  while b {\n      c();\n  }"), expected);
        assert_eq!(pasted("a.rs", "fn f() {\n|}\n", "a();\nb();\n"), "fn f() {\n    a();\n    b();\n|}\n");
        assert_eq!(pasted("a.rs", "fn f() {\n    |}\n", "a();\n"), "fn f() {\n    a();\n    |}\n");
        assert_eq!(pasted("a.rs", "fn f() {\n    let a = |;\n}\n", "g(\n    1,\n)"), "fn f() {\n    let a = g(\n        1,\n    )|;\n}\n");
    }

    #[test]
    fn blank_lines_lose_their_blanks() {
        assert_eq!(pasted("a.rs", "fn f() {\n    |\n}\n", "a();\n"), "fn f() {\n    a();\n|\n}\n");
        assert_eq!(pasted("a.rs", "fn f() {\n    |\n}\n", "\na();"), "fn f() {\n\n    a();|\n}\n");
    }

    #[test]
    fn strings_stay_as_they_are() {
        assert_eq!(pasted("a.rs", "fn f() {\n    |\n}\n", "g(\"a\nb\");"), "fn f() {\n    g(\"a\nb\");|\n}\n");
        assert_eq!(pasted("a.rs", "fn f() {\n    \"|\"\n}\n", "a\nb"), "fn f() {\n    \"a\nb|\"\n}\n");
    }

    #[test]
    fn strings_and_comments_take_text_as_theirs() {
        assert_eq!(pasted("a.java", "f(\"|\");", "a\"\n\tb\n"), "f(\"a\\\"\\n\" +\n        \"\\tb\\n|\");");
        assert_eq!(pasted("a.rs", "    // a|\nb", "c\n  d\n"), "    // ac\n    //   d|\nb");
        assert_eq!(pasted("a.rs", "    //| a\nb", "c"), "    //c| a\nb");
        assert_eq!(unescape(r#"a\n\"\d"#).as_deref(), Some("a\n\"\\d"));
        assert_eq!(unescape("a"), None);
        assert!(fits_string(r#"a\"b\\"#, '"') && !fits_string(r#"a\\"b"#, '"'));
    }

    /// IntelliJ's own cases, from `JsonCopyPasteTest`.
    #[test]
    fn json_gets_its_commas() {
        let cases = [
            ("{\"p\": \"|\"}", "\"quoted\"", "{\"p\": \"\\\"quoted\\\"|\"}"),
            ("{\"|\": \"foo\"}", "lorem\tdolor", "{\"lorem\\tdolor|\": \"foo\"}"),
            ("{\"q\": \"foo\"|}", "\"x\": 5", "{\"q\": \"foo\",\"x\": 5|}"),
            ("{\"q\": \"foo\"|}", "\"x\": 5,", "{\"q\": \"foo\",\"x\": 5|}"),
            ("{|\"q\": \"foo\"}", "\"x\": 5", "{\"x\": 5|,\"q\": \"foo\"}"),
            ("{|\"q\": \"foo\"}", "\"x\": 5,", "{\"x\": 5,|\"q\": \"foo\"}"),
            ("{\"s\": \"foo\",|\"q\": \"foo\"}", "\"x\": 5", "{\"s\": \"foo\",\"x\": 5|,\"q\": \"foo\"}"),
            ("[4|]", "\"a\"", "[4,\"a\"|]"),
            ("[4|]", "\"a\",", "[4,\"a\"|]"),
            ("[|4]", "\"a\"", "[\"a\"|,4]"),
            ("[3,|4]", "\"a\"", "[3,\"a\"|,4]"),
            ("{\"q\": 5|}", "  \t \"a\": true  \t ", "{\"q\": 5,  \t \"a\": true  \t |}"),
            ("[|\"q\"]", "  \t \"a\"  \t ", "[  \t \"a\",  \t |\"q\"]"),
            ("{\"q\": 5|}", "\"x\": {\"y\": [1]}", "{\"q\": 5,\"x\": {\"y\": [1]}|}"),
            ("{\"q\": |}", "[1]", "{\"q\": [1]|}"),
        ];
        for (text, paste, expected) in cases {
            assert_eq!(pasted("a.json", text, paste), expected, "{text}");
        }
        let (document, caret) = document("a.json", "{\n  \"react\"|: \"^16.5.2\",\n  \"b\": 1\n}");
        let edit = paste_line(&document, caret.start, "    \"react-dom\": \"^16.5.2\"\n", SmartKeysSettings::default());
        let expected = "{\n  \"react-dom\": \"^16.5.2\",\n  \"react\"|: \"^16.5.2\",\n  \"b\": 1\n}";
        assert_eq!(applied(&document, edit), expected);
        assert_eq!(unescape_json(r#"a\"\/\t\u00e9\ud83d\ude00\d"#).as_deref(), Some("a\"/\té😀\\d"));
    }

    /// IntelliJ's own cases, from `plugins/yaml/backend/testData/org/jetbrains/yaml/paste/data`, where some don't say where the
    /// caret goes.
    #[test]
    fn yaml_keeps_its_structure() {
        let cases = [
            ("top:\n  someKey1: start| end\n  someKey2: value2", " middle", "top:\n  someKey1: start middle end\n  someKey2: value2"),
            (
                "top:\n  someKey:\n    |",
                "key1:\n  subKey: val1\n\nkey2: val2",
                "top:\n  someKey:\n    key1:\n      subKey: val1\n\n    key2: val2",
            ),
            (
                "top:\n  someKey:\n    |",
                "  key1:\n    subKey: val1\n\n  key2: val2",
                "top:\n  someKey:\n    key1:\n      subKey: val1\n\n    key2: val2",
            ),
            ("top:\n  someKey:\n    |", "\n\n\n", "top:\n  someKey:\n    \n\n\n"),
            (
                "top:\n  someKey: value\n|",
                "  key1:\n    subKey: val1\n\n  key2: val2",
                "top:\n  someKey: value\n  key1:\n    subKey: val1\n\n  key2: val2",
            ),
            ("dependencies:\n  - |", "line1\nline2\nline3", "dependencies:\n  - line1\n  - line2\n  - line3|"),
            ("dependencies:\n  - |", "line1\n- line2\n- line3", "dependencies:\n  - line1\n  - line2\n  - line3|"),
            ("dependencies:\n  - |", "- line1\n- line2\n- line3", "dependencies:\n  - line1\n  - line2\n  - line3|"),
            ("top:\n  - |", "- item", "top:\n  - item"),
            ("top:\n  - |", "-item", "top:\n  - -item"),
            ("top:\n  - |", "- item1\n- item2\n- item3", "top:\n  - item1\n  - item2\n  - item3"),
            ("top:\n  - |", "-item1\n-item2\n-item3", "top:\n  - -item1\n  - -item2\n  - -item3"),
            ("top:\n  - |", "- item1\nitem2\n- item3", "top:\n  - item1\n  - item2\n  - item3"),
            ("top:\n  - some text | on line", "- item", "top:\n  - some text - item on line"),
            ("top:\n  - some text | on line", "-item", "top:\n  - some text -item on line"),
            ("top:\n  - some text | on line", "- item1\n- item2\n- item3", "top:\n  - some text - item1\n  - item2\n  - item3 on line"),
            ("top:\n  - some text | on line", "-item1\n-item2\n-item3", "top:\n  - some text -item1\n  - -item2\n  - -item3 on line"),
            ("top:\n  - some text | on line", "- item1\nitem2\n- item3", "top:\n  - some text - item1\n  - item2\n  - item3 on line"),
            ("top:\n  - some text on line|", "- item", "top:\n  - some text on line- item"),
            ("top:\n  - some text on line|", "-item", "top:\n  - some text on line-item"),
            ("top:\n  - some text on line|", "- item1\n- item2\n- item3", "top:\n  - some text on line- item1\n  - item2\n  - item3"),
            ("top:\n  - some text on line|", "-item1\n-item2\n-item3", "top:\n  - some text on line-item1\n  - -item2\n  - -item3"),
            ("top:\n  - some text on line|", "- item1\nitem2\n- item3", "top:\n  - some text on line- item1\n  - item2\n  - item3"),
            ("top:\n  - some text on line |", "- item", "top:\n  - some text on line - item"),
            ("top:\n  - some text on line |", "-item", "top:\n  - some text on line -item"),
            ("top:\n  - some text on line |", "- item1\n- item2\n- item3", "top:\n  - some text on line - item1\n  - item2\n  - item3"),
            ("top:\n  - some text on line |", "-item1\n-item2\n-item3", "top:\n  - some text on line -item1\n  - -item2\n  - -item3"),
            ("top:\n  - some text on line |", "- item1\nitem2\n- item3", "top:\n  - some text on line - item1\n  - item2\n  - item3"),
            (
                "top:\n  - one two -three | four",
                "- item1\n- item2\n- item3",
                "top:\n  - one two -three - item1\n  - item2\n  - item3| four",
            ),
            (
                "aaa:\n  bbb:\n    ccc:\n      - foo\n      - bar\n      - |\n      - boo",
                "just-text",
                "aaa:\n  bbb:\n    ccc:\n      - foo\n      - bar\n      - just-text\n      - boo",
            ),
            (
                "top:\n  someKey:\n  # use double list for clear indent\n  - - |",
                "key1:\n  subKey: val1\n\nkey2: val2",
                "top:\n  someKey:\n  # use double list for clear indent\n  - - key1:\n        subKey: val1\n\n      key2: val2",
            ),
            (
                "top:\n  someKey:\n  # use double list for clear indent\n  - - |",
                "  key1:\n    subKey: val1\n\n  key2: val2",
                "top:\n  someKey:\n  # use double list for clear indent\n  - - key1:\n        subKey: val1\n\n      key2: val2",
            ),
            (
                "top:\n  someKey:\n  # use double list for clear indent\n  - - |",
                "\n\n\n",
                "top:\n  someKey:\n  # use double list for clear indent\n  - - \n\n\n",
            ),
            (
                "top:\n  someKey:\n    |someWord|",
                "key1:\n  subKey: val1\n\nkey2: val2",
                "top:\n  someKey:\n    key1:\n      subKey: val1\n\n    key2: val2",
            ),
            (
                "top:\n  someKey:\n    |someWord|",
                "  key1:\n    subKey: val1\n\n  key2: val2",
                "top:\n  someKey:\n    key1:\n      subKey: val1\n\n    key2: val2",
            ),
            (
                "top:\n  someKey: some value|",
                "\nkey1:\n  subKey: val1\n\nkey2: val2",
                "top:\n  someKey: some value\nkey1:\n  subKey: val1\n\nkey2: val2|",
            ),
            (
                "top:\n  someKey: some|value",
                "\nkey1:\n  subKey: val1\n\nkey2: val2",
                "top:\n  someKey: some\nkey1:\n  subKey: val1\n\nkey2: val2|value",
            ),
            (
                "top:\n  subtop:\n    someKey1: some value 1\n    |someKey2: some value 1",
                "key1:\n  subKey: val1\n\nkey2: val2\n",
                "top:\n  subtop:\n    someKey1: some value 1\n    key1:\n      subKey: val1\n\n    key2: val2\n    |someKey2: some value 1",
            ),
            (
                "top:\n  subtop:\n    someKey1: some value 1\n    |someKey2: some value 1",
                "  key1:\n    subKey: val1\n\n  key2: val2\n",
                "top:\n  subtop:\n    someKey1: some value 1\n    key1:\n      subKey: val1\n\n    key2: val2\n    |someKey2: some value 1",
            ),
            (
                "top:\n  subtop:\n    someKey1: some value 1\n  |  someKey2: some value 1",
                "key1:\n  subKey: val1\n\nkey2: val2\n",
                "top:\n  subtop:\n    someKey1: some value 1\n  key1:\n    subKey: val1\n\n  key2: val2\n  |  someKey2: some value 1",
            ),
            (
                "top:\n  subtop:\n    someKey1: some value 1\n  |  someKey2: some value 1",
                "  key1:\n    subKey: val1\n\n  key2: val2\n",
                "top:\n  subtop:\n    someKey1: some value 1\n  key1:\n    subKey: val1\n\n  key2: val2\n  |  someKey2: some value 1",
            ),
            (
                "top:\n  subtop:\n    someKey1: some value 1\n  |  # Hello world",
                "key1:\n  subKey: val1\n\nkey2: val2",
                "top:\n  subtop:\n    someKey1: some value 1\n  key1:\n    subKey: val1\n\n  key2: val2|  # Hello world",
            ),
            (
                "top:\n  subtop:\n    someKey1: some value 1\n  |  # Hello world",
                "  key1:\n    subKey: val1\n\n  key2: val2",
                "top:\n  subtop:\n    someKey1: some value 1\n  key1:\n    subKey: val1\n\n  key2: val2|  # Hello world",
            ),
            ("top:\n  |first: value1\n", "next.subKey:", "top:\n  next:\n    subKey:|\n  first: value1\n"),
            ("top:\n  |\n  first: value1\n", "next.subKey", "top:\n  next:\n    subKey:|\n  first: value1\n"),
            (
                "top:\n  first: value1\n  |\n  last: value2\n",
                "next.subKey:  ",
                "top:\n  first: value1\n  next:\n    subKey:|\n  last: value2\n",
            ),
            ("top:\n  first: value1\n  |last: value2\n", "next.subKey", "top:\n  first: value1\n  next:\n    subKey:|\n  last: value2\n"),
            (
                "top:\n  middle: &an\n    first:\n      - hello\n      - world\n    |\n    last: value2\n",
                "next.subKey",
                "top:\n  middle: &an\n    first:\n      - hello\n      - world\n    next:\n      subKey:|\n    last: value2\n",
            ),
            ("top:\n  first: value1\n  |\n", "next.subKey", "top:\n  first: value1\n  next:\n    subKey:|\n"),
            ("top:\n  first: value1\n|", "next.subKey", "top:\n  first: value1\nnext:\n  subKey:|"),
            (
                "#additional empty lines at the end\ntop:\n  first: value1\n|\n\n",
                "next.subKey",
                "#additional empty lines at the end\ntop:\n  first: value1\nnext:\n  subKey:|\n\n",
            ),
            (
                "#empty lines before caret\ntop:\n  first: value1\n\n\n|",
                "next.subKey",
                "#empty lines before caret\ntop:\n  first: value1\n\n\nnext:\n  subKey:|",
            ),
            (
                "#empty lines before and after caret\ntop:\n  first: value1\n\n\n|\n\n",
                "next.subKey",
                "#empty lines before and after caret\ntop:\n  first: value1\n\n\nnext:\n  subKey:|\n\n",
            ),
            ("top:\n  first: start |\n", "next.subKey", "top:\n  first: start next.subKey|\n"),
            ("key.|.top: value\n", "next.subKey", "key.next.subKey|.top: value\n"),
            ("top:\n  next: value1\n  |\n", "some strange text", "top:\n  next: value1\n  some strange text|\n"),
            ("top:\n  next: value1\n  key:\n    |\n", "some. strange. text", "top:\n  next: value1\n  key:\n    some. strange. text|\n"),
            ("top:\n  next: value1\n  key:\n    |\n", "some.strange..text", "top:\n  next: value1\n  key:\n    some.strange..text|\n"),
            ("top:\n  next: value1\n  key:\n    |\n", "'quoted.string'", "top:\n  next: value1\n  key:\n    'quoted.string'\n"),
            ("top:\n  next: value1\n  key:\n    |\n", "\"quoted.string\"", "top:\n  next: value1\n  key:\n    \"quoted.string\"\n"),
            ("top:\n  next: value1\n  key:\n    |\n", "[x.y]", "top:\n  next: value1\n  key:\n    [x.y]|\n"),
            ("top:\n  next: value1\n  |\n", "word", "top:\n  next: value1\n  word|\n"),
            (
                "top:\n  |first: value1\n  next:\n    hello: world\n",
                "next.subKey",
                "top:\n  first: value1\n  next:\n    subKey:|\n    hello: world\n",
            ),
            (
                "top:\n  |first: value1\n  next:\n    hello: world\n    subKey: already defined\n",
                "next.subKey",
                "top:\n  first: value1\n  next:\n    hello: world\n    subKey:| already defined\n",
            ),
            (
                "top:\n  |first: value1\n  next:\n  - item1\n  - item2\n",
                "next.subKey",
                "top:\n  next.subKey|first: value1\n  next:\n  - item1\n  - item2\n",
            ),
            ("top:\n  next: value1\n  key:\n    |\n", "'x'.\">\"", "top:\n  next: value1\n  key:\n    'x':\n      \">\":\n"),
            ("top:\n  key:\n    |", "next.subKey", "top:\n  key:\n    next:\n      subKey:|"),
            (
                "top:\n  prev: >\n    block scalar text here\n  key:\n    |",
                "next.subKey",
                "top:\n  prev: >\n    block scalar text here\n  key:\n    next:\n      subKey:|",
            ),
            (
                "top:\n  key1: hello\n  |",
                "workspace{w1}/next.^sub[Key]*(%magic%)",
                "top:\n  key1: hello\n  workspace{w1}/next:\n    ^sub[Key]*(%magic%):|",
            ),
            (".top:\n  key1: hello\n|\n", ".leading.subKey", ".top:\n  key1: hello\n.leading:\n  subKey:|\n"),
        ];
        for (text, paste, expected) in cases {
            let result = pasted("a.yaml", text, paste);
            let result = if expected.contains('|') { result } else { result.replace('|', "") };
            assert_eq!(result, expected, "{paste:?} in {text:?}");
        }
        // Ours: the text of a block scalar stays one.
        assert_eq!(pasted("a.yaml", "a: >\n  b |\n", "c\n  d\ne"), "a: >\n  b c\n    d\n  e|\n");
        assert_eq!(pasted("a.yaml", "- a: \"|\"\n", "b\nc"), "- a: \"b\nc|\"\n");
    }

    #[test]
    fn a_whole_line_goes_above() {
        let (text, caret) = document("a.txt", "one\nt|wo");
        assert_eq!(applied(&text, paste_line(&text, caret.start, "six", SmartKeysSettings::default())), "one\nsix\nt|wo");
        let (document, caret) = document("a.rs", "fn f() {\n    |b();\n}");
        let edit = paste_line(&document, caret.start, "  a();\n", SmartKeysSettings::default());
        assert_eq!(applied(&document, edit), "fn f() {\n    a();\n    |b();\n}");
    }
}
