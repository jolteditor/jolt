// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/util/src/com/intellij/util/io/URLUtil.java (`findUrl`)
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/IssueNavigationConfiguration.java (`findIssueLinks`)
// - platform/lang-impl/src/com/intellij/openapi/paths/GlobalPathReferenceProvider.java (`isWebReferenceUrl`)
// - platform/consoleView/impl/src/com/intellij/execution/filters/UrlFilter.java

//! The web addresses written in a text that lead to their pages (`WebReference`).

use std::ops::Range;
use std::sync::LazyLock;

use jolt_syntax::Addresses;
use regex::Regex;

use crate::document::Document;

/// `URLUtil.URL_WITH_PARENS_PATTERN`, whose look behind `www.` is in [`find`].
static ADDRESS: LazyLock<Regex> = LazyLock::new(|| {
    let address = r"\b(mailto:|(?:news|(?:ht|f)tps?)://|www\.)[-A-Za-z0-9+$&@#/%?=~_|!:,.;()]*[-A-Za-z0-9+$&@#/%=~_|()]";
    Regex::new(address).expect("the pattern is right")
});

/// `URLUtil.FILE_URL_PATTERN_OPTIMIZED`.
static FILE_ADDRESS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\bfile:(?:/|[A-Za-z]:)[^\s()\[\]]*[^\s()\[\]:;?!,.]").expect("the pattern is right"));

/// Lines longer than this aren't searched, nor what is further from a place in a line than this.
pub(crate) const LONGEST_LINE: usize = 4096;

/// An address in a text.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WebLink {
    pub range: Range<usize>,
    pub address: String,
    /// It is colored as a link.
    pub is_colored: bool,
}

/// The first address in the bytes of `text` from `from` on, without a parenthesis that has no pair in it (`URLUtil.findUrl`).
fn find(text: &str, mut from: usize) -> Option<Range<usize>> {
    loop {
        let found = ADDRESS.captures_at(text, from)?;
        let (whole, scheme) = (found.get(0)?, found.get(1)?);
        if scheme.as_str() == "www." && text[..whole.start()].ends_with('.') {
            from = whole.start() + 1;
            continue;
        }
        let mut open = Vec::new();
        for (index, char) in text[..whole.end()].char_indices().skip_while(|(index, _)| *index < scheme.end()) {
            match char {
                '(' => open.push(index),
                ')' if open.pop().is_none() => return Some(whole.start()..index),
                _ => {}
            }
        }
        return Some(whole.start()..open.first().copied().unwrap_or(whole.end()));
    }
}

/// `GlobalPathReferenceProvider.isWebReferenceUrl`.
fn is_web(address: &str) -> bool {
    ["http://", "https://", "about:", "mailto:"].iter().any(|start| address.starts_with(start))
}

/// The addresses in a plain text and what they lead to (`IssueNavigationConfiguration.findIssueLinks` without issues).
pub fn links_in(text: &str) -> Vec<(Range<usize>, String)> {
    let mut links = Vec::new();
    let mut at = 0;
    while let Some(found) = find(text, at).filter(|found| !found.is_empty()) {
        let address = &text[found.clone()];
        at = found.end;
        links.push((found, if address.starts_with("www.") { format!("http://{address}") } else { address.to_owned() }));
    }
    links
}

/// The `file:` addresses in a plain text.
pub fn file_addresses_in(text: &str) -> Vec<(Range<usize>, FileAddress)> {
    if !text.contains("file:") {
        return Vec::new();
    }
    FILE_ADDRESS.find_iter(text).filter_map(|found| Some((found.range(), FileAddress::of(found.as_str())?))).collect()
}

/// The path in a `file:` address, and the line and the column after it, counted from 1.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileAddress {
    pub path: String,
    pub position: Option<(u32, u32)>,
}

impl FileAddress {
    /// `UrlFilter.buildFileHyperlinkInfo`. IntelliJ opens an address with a host in the browser. Here the host is left out, as programs
    /// write the name of their own computer.
    pub fn of(address: &str) -> Option<Self> {
        let rest = address.strip_prefix("file:")?;
        let path = rest.strip_prefix("//").map_or(Some(rest), |rest| Some(&rest[rest.find('/')?..]))?;
        let number = |path: &str| {
            let (path, number) = path.rsplit_once(':')?;
            Some((path.len(), number.parse::<u32>().ok()?))
        };
        let (end, position) = match number(path) {
            Some((end, last)) => match number(&path[..end]) {
                Some((end, line)) => (end, Some((line, last))),
                None => (end, Some((last, 1))),
            },
            None => (path.len(), None),
        };
        let path = percent_encoding::percent_decode_str(&path[..end]).decode_utf8_lossy();
        let is_windows = matches!(path.as_bytes(), [b'/', drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic());
        Some(Self { path: path[usize::from(is_windows)..].into(), position })
    }
}

/// A plain text as HTML with its addresses as links (`IssueLinkHtmlRenderer.formatTextWithLinks`).
pub fn with_links(text: &str) -> String {
    let escape = jolt_ui::notification_balloon::escape_html;
    let (mut html, mut end) = (String::new(), 0);
    for (range, address) in links_in(text) {
        html += &format!("{}<a href=\"{}\">{}</a>", escape(&text[end..range.start]), escape(&address), escape(&text[range.clone()]));
        end = range.end;
    }
    html + &escape(&text[end..])
}

/// The addresses in the characters `range` of a console: whole lines, or parts of very long ones, which have none (`UrlFilter`).
pub(crate) fn console_links(document: &Document, range: Range<usize>) -> Vec<WebLink> {
    let rope = document.rope();
    let mut links = Vec::new();
    let mut start = rope.char_to_byte(range.start);
    let first = document.position_of(range.start).0;
    for (index, line) in rope.slice(range).lines().enumerate() {
        if first + index < document.line_count() && document.line_len(first + index) <= LONGEST_LINE {
            links.extend(links_in(&line.to_string()).into_iter().map(|(found, address)| {
                let range = rope.byte_to_char(start + found.start)..rope.byte_to_char(start + found.end);
                WebLink { range, address, is_colored: true }
            }));
        }
        start += line.len_bytes();
    }
    links
}

/// The characters `range` with the rest of their lines, or as much of very long ones as an address there may take.
pub(crate) fn near(document: &Document, range: Range<usize>) -> Range<usize> {
    let (line, column) = document.position_of(range.start);
    let before = if document.line_len(line) <= LONGEST_LINE { column } else { column.min(LONGEST_LINE) };
    let (line, column) = document.position_of(range.end);
    let after = document.line_len(line).saturating_sub(column);
    let after = if document.line_len(line) <= LONGEST_LINE { after } else { after.min(LONGEST_LINE) };
    range.start - before..range.end + after
}

/// The addresses that lead somewhere in the characters `range`: whole lines, or [`near`] what shows of very long ones.
pub(crate) fn web_links(document: &Document, range: Range<usize>) -> Vec<WebLink> {
    let Some(syntax) = document.syntax() else { return Vec::new() };
    let rope = document.rope();
    let bytes = rope.char_to_byte(range.start)..rope.char_to_byte(range.end);
    let is_markup = matches!(syntax.language().name, "html" | "xml");
    let mut links = Vec::new();
    let mut add = |range: Range<usize>, address: &str, is_colored| {
        let address = if is_markup { address.replace("&amp;", "&") } else { address.to_owned() };
        links.push(WebLink { range: rope.byte_to_char(range.start)..rope.byte_to_char(range.end), address, is_colored });
    };
    for (part, addresses) in syntax.address_parts(rope, bytes.clone()) {
        let part = part.start.max(bytes.start)..part.end.min(bytes.end);
        // The tree may be of the text before a change.
        let Some(text) = rope.get_byte_slice(part.clone()).filter(|_| part.start < part.end) else { continue };
        let mut start = part.start;
        for line in text.lines() {
            let (from, line) = (start, line);
            start += line.len_bytes();
            if line.len_bytes() > LONGEST_LINE {
                continue;
            }
            let line = line.to_string();
            if addresses == Addresses::Whole {
                if is_web(&line) {
                    add(from..from + line.trim_end().len(), line.trim_end(), false);
                }
                continue;
            }
            let mut at = 0;
            while let Some(found) = find(&line, at).filter(|found| !found.is_empty()) {
                let address = &line[found.clone()];
                at = found.end;
                let place = from + found.start..from + found.end;
                // What a link leads to isn't its text.
                let is_bare = addresses == Addresses::Bare && !line[..found.start].ends_with("](");
                if is_bare {
                    if address.starts_with("mailto:") {
                        continue;
                    }
                    let address = if address.starts_with("www.") { format!("http://{address}") } else { address.to_owned() };
                    add(place, &address, true);
                } else if is_web(address) {
                    add(place, address, false);
                }
            }
        }
    }
    links
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_near_in_long_lines() {
        let text = format!("[{}]\nshort", "{\"a\":\"https://a.org\"},".repeat(1000));
        let mut document = Document::from_text(&text);
        document.set_language(jolt_util::machine_path::MachinePath::new("a.json"));
        document.parse(None);
        let (long, all) = (document.line_len(0), document.len_chars());
        assert_eq!(near(&document, 9000..9100), 9000 - LONGEST_LINE..9100 + LONGEST_LINE);
        assert_eq!([near(&document, 5..9), near(&document, long - 3..all - 2)], [0..9 + LONGEST_LINE, long - 3 - LONGEST_LINE..all]);
        assert_eq!(near(&document, all - 2..all - 2), all - 5..all);
        let within = |links: Vec<WebLink>| {
            links.into_iter().map(|link| link.range).filter(|link| link.start >= 9000 && link.end <= 9100).collect::<Vec<_>>()
        };
        let found = within(web_links(&document, near(&document, 9000..9100)));
        assert_eq!((found.len(), &found), (4, &within(web_links(&document, 0..all))));
    }

    fn links(name: &str, text: &str) -> Vec<String> {
        let mut document = Document::from_text(text);
        document.set_language(jolt_util::machine_path::MachinePath::new(name));
        document.parse(None);
        web_links(&document, 0..document.len_chars()).into_iter().map(|link| link.address).collect()
    }

    #[test]
    fn addresses_in_a_console() {
        let document = Document::from_text("\u{e9} http://a.example\nsee www.b.example, (https://c.example/d)\n");
        let links = console_links(&document, document.char_index(1, 0)..document.len_chars());
        let found: Vec<_> = links.iter().map(|link| (link.range.clone(), link.address.as_str())).collect();
        assert_eq!(found, [(23..36, "http://www.b.example"), (39..58, "https://c.example/d")]);
    }

    #[test]
    fn addresses_in_comments_and_strings() {
        let java = "// See https://example.com/a(b)c) and www.example.com, ftp://example.com/x.\n/* mailto:a@example.com http://example.com/x?y=1&z=2#q. */\nclass Links {\n    String a = \"HTTPS://example.com/upper about:blank\"; // (http://example.com/(x\n}\n";
        let expected = ["https://example.com/a(b)c", "mailto:a@example.com", "http://example.com/x?y=1&z=2#q", "http://example.com/"];
        assert_eq!(links("A.java", java), expected);
        assert_eq!(
            links("a.html", "<a href=\"https://example.com/?a=1&amp;b=2\">https://example.com</a>"),
            ["https://example.com/?a=1&b=2"]
        );
    }

    #[test]
    fn values_that_are_addresses() {
        assert_eq!(links("a.json", r#"{"a": "https://a.b/c", "b": "x https://a.b/d", "c": ["https://a.b/e"]}"#), ["https://a.b/c"]);
        assert_eq!(links("a.yaml", "a: https://a.b/c d\nb: x https://a.b/e\nq: about:blank\n"), ["https://a.b/c d", "about:blank"]);
    }

    #[test]
    fn addresses_in_markdown() {
        let text = "a https://a.b/c, www.a.b/d [e](https://a.b/f) mailto:a@b.c x.www.g.h\n";
        assert_eq!(links("a.md", text), ["https://a.b/c", "http://www.a.b/d", "https://a.b/f"]);
    }

    #[test]
    fn file_addresses_have_a_path_and_a_position() {
        let found = |text: &str| {
            let found = file_addresses_in(text).into_iter();
            found.map(|(range, address)| (text[range].to_owned(), address.path, address.position)).collect::<Vec<_>>()
        };
        let one = |address: &str, path: &str, position| vec![(address.to_owned(), path.to_owned(), position)];
        assert_eq!(found("See file:///a/b%20c.rs:3:4."), one("file:///a/b%20c.rs:3:4", "/a/b c.rs", Some((3, 4))));
        assert_eq!(found("(file:/a/b.rs:3)"), one("file:/a/b.rs:3", "/a/b.rs", Some((3, 1))));
        assert_eq!(found("file://build/a+b, next"), one("file://build/a+b", "/a+b", None));
        assert_eq!(found("file:///C:/a.rs"), one("file:///C:/a.rs", "C:/a.rs", None));
        assert_eq!(found("file: a, profile:/a"), Vec::new());
    }
}
