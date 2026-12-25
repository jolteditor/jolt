//! The tags of an HTML, XML or JSX text and which belong together, also while they are being written. HTML and XML are
//! read here, as their grammars make little of an unfinished tag; that of JSX knows best what is a tag in code.

use std::ops::Range;

use ropey::Rope;
use tree_sitter::Node;

use crate::markup::{self, Tag, VOID_ELEMENTS};
use crate::{Language, Syntax};

/// Longer texts have none, as they are read whole.
const LIMIT: usize = 4 * 1024 * 1024;
/// HTML elements whose text has no tags in it.
pub(crate) const RAW_ELEMENTS: &[&str] = &["script", "style", "textarea", "title"];

/// Ranges are of bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagPart {
    /// With its brackets, as far as they are there.
    pub range: Range<usize>,
    /// As written; empty in `<>`.
    pub name: String,
    pub name_range: Range<usize>,
    pub is_end: bool,
    /// `<a/>`, or an HTML element that never has an end.
    pub is_whole: bool,
    /// Whether its `>` is there.
    pub is_ended: bool,
    /// Its attributes' values, with quotes.
    pub values: Vec<Range<usize>>,
    /// The other tag of the element.
    pub pair: Option<usize>,
    /// For a start tag: where its element ends, by its own end tag or by an outer one's.
    pub until: usize,
}

#[derive(Debug, Clone, Default)]
pub struct Tags {
    pub parts: Vec<TagPart>,
    /// Comments, instructions and the like.
    pub others: Vec<Range<usize>>,
}

impl Language {
    /// Whether it can have tags.
    pub fn has_tags(&self) -> bool {
        self.is_markup() || matches!(self.name, "javascript" | "tsx")
    }
}

impl TagPart {
    /// Whether a byte is between its name and its end, and not in a value.
    pub fn has_between(&self, at: usize) -> bool {
        let within = self.range.start < at && if self.is_ended { at < self.range.end } else { at <= self.range.end };
        within && at >= self.name_range.end && !self.values.iter().any(|value| value.start < at && at < value.end)
    }
}

impl Tags {
    fn new(mut parts: Vec<TagPart>, others: Vec<Range<usize>>, end: usize, is_html: bool) -> Self {
        let is_same = |a: &str, b: &str| a == b || is_html && a.eq_ignore_ascii_case(b);
        let mut open: Vec<usize> = Vec::new();
        for index in 0..parts.len() {
            parts[index].until = end;
            if parts[index].is_whole {
                continue;
            }
            if !parts[index].is_end {
                open.push(index);
                continue;
            }
            let Some(place) = open.iter().rposition(|start| is_same(&parts[*start].name, &parts[index].name)) else { continue };
            let until = parts[index].range.start;
            parts[open[place]].pair = Some(index);
            for ended in open.drain(place..) {
                parts[ended].until = until;
            }
        }
        for index in 0..parts.len() {
            if let Some(end) = parts[index].pair.filter(|_| !parts[index].is_end) {
                parts[end].pair = Some(index);
            }
        }
        Self { parts, others }
    }

    /// The start tags of the elements that a byte is in, the innermost last.
    pub fn around(&self, at: usize) -> impl DoubleEndedIterator<Item = &TagPart> {
        self.parts.iter().filter(move |part| !part.is_end && !part.is_whole && part.range.end <= at && at <= part.until)
    }

    /// The tag whose name has a byte in it or at its edge.
    pub fn named_at(&self, at: usize) -> Option<&TagPart> {
        self.parts.iter().find(|part| part.name_range.start <= at && at <= part.name_range.end)
    }
}

fn is_name_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || matches!(byte, b'_' | b':') || !byte.is_ascii()
}

fn is_name(byte: u8) -> bool {
    is_name_start(byte) || byte.is_ascii_digit() || matches!(byte, b'-' | b'.')
}

/// The tags of an HTML or XML text.
fn read(text: &str, is_html: bool) -> Tags {
    let bytes = text.as_bytes();
    let find = |from: usize, end: &str| text.get(from..).and_then(|rest| rest.find(end)).map_or(text.len(), |at| from + at + end.len());
    let (mut parts, mut others) = (Vec::new(), Vec::new());
    let mut at = 0;
    while let Some(start) = memchr(bytes, at) {
        let rest = &bytes[start..];
        let other = match rest {
            [b'<', b'!', b'-', b'-', ..] => Some(find(start + 4, "-->")),
            [b'<', b'!', b'[', ..] => Some(find(start + 3, "]]>")),
            [b'<', b'!', ..] => Some(declaration_end(bytes, start)),
            [b'<', b'?', ..] => Some(find(start + 2, if is_html { ">" } else { "?>" })),
            _ => None,
        };
        if let Some(end) = other {
            others.push(start..end);
            at = end;
            continue;
        }
        let is_end = rest.get(1) == Some(&b'/');
        let from = start + 1 + usize::from(is_end);
        if !bytes.get(from).is_some_and(|byte| is_name_start(*byte)) {
            at = start + 1;
            continue;
        }
        let mut place = from;
        while bytes.get(place).is_some_and(|byte| is_name(*byte)) {
            place += 1;
        }
        let name_range = from..place;
        let (mut values, mut is_ended, mut is_whole) = (Vec::new(), false, false);
        while let Some(byte) = bytes.get(place) {
            match byte {
                b'>' => {
                    is_ended = true;
                    is_whole = bytes[place - 1] == b'/' && !values.last().is_some_and(|value: &Range<usize>| value.end == place);
                    place += 1;
                    break;
                }
                b'<' => break,
                b'=' => {
                    place += 1;
                    while bytes.get(place).is_some_and(u8::is_ascii_whitespace) {
                        place += 1;
                    }
                    let value = place;
                    match bytes.get(place) {
                        Some(quote @ (b'"' | b'\'')) => {
                            place += 1;
                            while bytes.get(place).is_some_and(|byte| byte != quote) {
                                place += 1;
                            }
                            place = (place + 1).min(bytes.len());
                        }
                        _ => {
                            while bytes.get(place).is_some_and(|byte| !byte.is_ascii_whitespace() && !matches!(byte, b'>' | b'<')) {
                                place += 1;
                            }
                            // `<a b=c/>` of XML ends there, and so does it in what people write.
                            if place > value && bytes[place - 1] == b'/' && bytes.get(place) == Some(&b'>') {
                                place -= 1;
                            }
                        }
                    }
                    if place > value {
                        values.push(value..place);
                    }
                }
                _ => place += 1,
            }
        }
        let name = text[name_range.clone()].to_owned();
        let lower = name.to_ascii_lowercase();
        is_whole |= is_html && !is_end && VOID_ELEMENTS.contains(&lower.as_str());
        at = place;
        if is_html && !is_end && is_ended && !is_whole && RAW_ELEMENTS.contains(&lower.as_str()) {
            let end = text.as_bytes()[place..]
                .windows(lower.len() + 2)
                .position(|window| window.starts_with(b"</") && window[2..].eq_ignore_ascii_case(lower.as_bytes()));
            at = end.map_or(text.len(), |end| place + end);
        }
        parts.push(TagPart { range: start..place, name, name_range, is_end, is_whole, is_ended, values, pair: None, until: 0 });
    }
    Tags::new(parts, others, text.len(), is_html)
}

fn memchr(bytes: &[u8], from: usize) -> Option<usize> {
    bytes.get(from..)?.iter().position(|byte| *byte == b'<').map(|at| from + at)
}

/// `<!DOCTYPE a [ ... ]>`.
fn declaration_end(bytes: &[u8], start: usize) -> usize {
    let mut depth = 0_usize;
    for (at, byte) in bytes.iter().enumerate().skip(start) {
        match byte {
            b'[' => depth += 1,
            b']' => depth = depth.saturating_sub(1),
            b'>' if depth == 0 => return at + 1,
            _ => {}
        }
    }
    bytes.len()
}

impl Syntax {
    /// Whether what is at the byte can be a CSS name, which may have hyphens: in a style sheet, or in the value of a `class`.
    pub fn is_css_name(&self, rope: &Rope, at: usize) -> bool {
        let Some(tree) = self.tree() else { return false };
        let Some(leaf) = tree.root_node().descendant_for_byte_range(at, at) else { return false };
        let mut nodes = std::iter::successors(Some(leaf), |node| node.parent());
        if self.language().name == "css" {
            return !nodes.any(|node| matches!(node.kind(), "comment" | "string_value"));
        }
        nodes.any(|node| match node.kind() {
            "style_element" => leaf.kind() == "raw_text",
            "attribute" | "jsx_attribute" => {
                let name = node.child(0).filter(|name| at >= name.end_byte());
                let name = name.map(|name| rope.byte_slice(name.byte_range()).to_string());
                name.is_some_and(|name| ["class", "className"].iter().any(|class| name.eq_ignore_ascii_case(class)))
            }
            _ => false,
        })
    }

    /// A tag of the tree, without what it goes with.
    pub(crate) fn tag_part(&self, rope: &Rope, node: Node) -> TagPart {
        let tag = markup::tag(node);
        let nameless = node.start_byte() + if tag == Some(Tag::End) { 2 } else { 1 };
        let name_range = markup::name(node).map_or(nameless..nameless, |name| name.byte_range());
        let name = rope.get_byte_slice(name_range.clone()).map(|name| name.to_string()).unwrap_or_default();
        let mut cursor = node.walk();
        let attributes = node.children(&mut cursor).filter(|child| markup::is_attribute(*child));
        let is_void = self.language().name == "html" && VOID_ELEMENTS.contains(&name.to_lowercase().as_str());
        TagPart {
            range: node.byte_range(),
            name,
            name_range,
            is_end: tag == Some(Tag::End),
            is_whole: tag == Some(Tag::Empty) || tag == Some(Tag::Start) && is_void,
            is_ended: !node.child(node.child_count().saturating_sub(1) as u32).is_some_and(|last| last.is_missing()),
            values: attributes.filter_map(|attribute| Some(attribute.child(2)?.byte_range())).collect(),
            pair: None,
            until: 0,
        }
    }

    /// The tags of the text; of code those that its tree has.
    pub fn tags(&self, rope: &Rope) -> Option<Tags> {
        let language = self.language();
        if !language.has_tags() || rope.len_bytes() > LIMIT {
            return None;
        }
        if language.is_markup() {
            return Some(read(&rope.to_string(), language.name == "html"));
        }
        let mut parts = Vec::new();
        let mut open: Vec<Node> = vec![self.tree()?.root_node()];
        while let Some(node) = open.pop() {
            if markup::tag(node).is_some() {
                parts.push(self.tag_part(rope, node));
            }
            open.extend((0..node.child_count()).rev().filter_map(|index| node.child(index as u32)));
        }
        Some(Tags::new(parts, Vec::new(), rope.len_bytes(), false))
    }

    /// The bytes of a page's scripts and styles.
    pub fn scripts(&self) -> Vec<Range<usize>> {
        let mut found = Vec::new();
        let mut open: Vec<Node> = self.tree().map(|tree| tree.root_node()).into_iter().collect();
        while let Some(node) = open.pop() {
            if node.kind() == "raw_text" {
                found.push(node.byte_range());
            }
            open.extend((0..node.child_count()).rev().filter_map(|index| node.child(index as u32)));
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names of the start tags, with `!` those without an end.
    fn names(text: &str) -> String {
        let tags = read(text, true);
        let starts = tags.parts.iter().filter(|part| !part.is_end && !part.is_whole);
        starts.map(|part| format!("{}{}", part.name, if part.pair.is_some() { "" } else { "!" })).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn tags_belong_together() {
        assert_eq!(names("<a><b>c</b></a>"), "a b");
        assert_eq!(names("<a><b>c</a>"), "a b!");
        assert_eq!(names("<b><b></b>"), "b! b");
        assert_eq!(names("<a b=\">\"><br><c/></A><d"), "a d!");
        assert_eq!(names("<!-- <a> --><![CDATA[<b>]]><script>if (a<b) {}</script><c>"), "script c!");
        assert_eq!(names("a < b <c d=e/>"), "");
    }

    #[test]
    fn places_have_elements_around() {
        let text = "<a><b>c</a> <d>e";
        let around = |at: usize| read(text, true).around(at).map(|part| part.name.clone()).collect::<String>();
        assert_eq!([around(3), around(7), around(11), around(16)], ["a", "ab", "", "d"]);
    }
}
