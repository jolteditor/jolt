//! The tags of HTML, XML and JSX, for whose parts each grammar has names of its own.

use std::ops::Range;

use ropey::Rope;
use tree_sitter::Node;

use crate::{Language, Syntax};

/// HTML elements without contents, which have no end tag.
pub(crate) const VOID_ELEMENTS: &[&str] =
    &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"];

/// How far before what shows a tag that isn't finished is looked for, in bytes.
const LONGEST_UNFINISHED_TAG: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tag {
    Start,
    End,
    /// `<a/>`.
    Empty,
}

impl Language {
    /// Whether its text is all tags and what is between them.
    pub fn is_markup(&self) -> bool {
        matches!(self.name, "html" | "xml")
    }
}

pub(crate) fn tag(node: Node) -> Option<Tag> {
    Some(match node.kind() {
        "start_tag" | "jsx_opening_element" | "STag" => Tag::Start,
        "end_tag" | "jsx_closing_element" | "ETag" => Tag::End,
        "self_closing_tag" | "jsx_self_closing_element" | "EmptyElemTag" => Tag::Empty,
        _ => return None,
    })
}

/// Tags with what is between them. One of JSX without contents is its own tag.
pub(crate) fn is_element(node: Node) -> bool {
    matches!(node.kind(), "element" | "script_element" | "style_element" | "jsx_element" | "jsx_fragment" | "jsx_self_closing_element")
}

/// Whether a part of a tag is an attribute with its value.
pub(crate) fn is_attribute(node: Node) -> bool {
    matches!(node.kind(), "attribute" | "jsx_attribute" | "Attribute")
}

/// Text between tags.
pub(crate) fn is_text(node: Node) -> bool {
    matches!(node.kind(), "text" | "jsx_text" | "CharData")
}

/// The first tag of an element.
pub(crate) fn opening(element: Node) -> Option<Node> {
    let first = if tag(element).is_some() { Some(element) } else { element.child(0) };
    first.filter(|first| matches!(tag(*first), Some(Tag::Start | Tag::Empty)))
}

pub(crate) fn closing(element: Node) -> Option<Node> {
    let last = element.child(element.child_count().checked_sub(1)? as u32)?;
    (tag(last) == Some(Tag::End)).then_some(last)
}

/// A tag's name.
pub(crate) fn name(tag: Node) -> Option<Node> {
    let named = tag.child_by_field_name("name");
    named.or_else(|| tag.children(&mut tag.walk()).find(|child| matches!(child.kind(), "tag_name" | "Name")))
}

/// The namespace in a tag's or an attribute's name in XML: before the colon, or behind it in `xmlns:a`.
pub(crate) fn prefix(rope: &Rope, name: Node) -> Option<Range<usize>> {
    let named = name.parent().filter(|_| name.kind() == "Name")?;
    let end = name.start_byte() + rope.get_byte_slice(name.byte_range())?.bytes().position(|byte| byte == b':')?;
    let declares = rope.byte_slice(name.start_byte()..end) == "xmlns" && is_attribute(named);
    let prefix = if declares { end + 1..name.end_byte() } else { name.start_byte()..end };
    (tag(named).is_some() || is_attribute(named)).then_some(prefix)
}

/// The entities in an attribute's value in HTML, which the grammar doesn't tell apart.
pub(crate) fn entities_in_value(rope: &Rope, value: Node) -> Vec<Range<usize>> {
    if value.kind() != "quoted_attribute_value" {
        return Vec::new();
    }
    let text = rope.byte_slice(value.byte_range()).to_string();
    let entity = |(at, _): (usize, &str)| {
        let len = text[at..].find(';')?;
        let name = text[at + 1..at + len].trim_start_matches('#');
        let start = value.start_byte() + at;
        (!name.is_empty() && name.bytes().all(|byte| byte.is_ascii_alphanumeric())).then(|| start..start + len + 1)
    };
    text.match_indices('&').filter_map(entity).collect()
}

/// The parts of something like a tag that show on its background, each with its capture, where the grammar doesn't tell them
/// apart (`HtmlHighlightingLexer`, `XmlHighlightingLexer`). None for what the rules of the language do.
pub(crate) fn on_tag(rope: &Rope, node: Node, shown: &Range<usize>) -> Option<Vec<(Range<usize>, &'static str)>> {
    let mut parts = Vec::new();
    match node.kind() {
        // `<?` and `?>` aren't on it.
        "XMLDecl" => parts.push((crate::inside(&node.byte_range(), 2), "tag.whole")),
        "PI" | "StyleSheetPI" | "XmlModelPI" => {
            let target = node.child(1)?.byte_range();
            let text = rope.byte_slice(target.end..node.end_byte().saturating_sub(2).max(target.end)).to_string();
            let content = target.end + text.len() - text.trim_start().len()..target.end + text.trim_end().len();
            parts.push((target, "tag.whole"));
            if content.is_empty() {
                return Some(parts);
            }
            parts.push((content.clone(), "tag.whole"));
            if node.kind() == "PI" {
                parts.push((content, "string"));
            }
        }
        "doctype" => {
            let text = rope.byte_slice(node.byte_range()).to_string();
            let mut at = 0;
            for (i, word) in doctype_words(&text).enumerate() {
                at += text[at..].find(word)?;
                let word = node.start_byte() + at..node.start_byte() + at + word.len();
                at += word.len();
                let capture = match (i, rope.byte(word.start)) {
                    (0, _) => None,
                    (1, _) => Some("tag.attribute"),
                    (_, b'"' | b'\'') => Some("string"),
                    _ => None,
                };
                parts.push((word.clone(), "tag.whole"));
                parts.extend(capture.map(|capture| (word, capture)));
            }
        }
        // A tag that is being written. The rest of a file can be in such a node, so only what shows is looked at.
        // Or no tag, but a sign in the text.
        "ERROR" | "start_tag" | "self_closing_tag" if node.kind() == "ERROR" || !starts_name(rope, node.start_byte() + 1) => {
            let mut start = None;
            let mut cursor = node.walk();
            let mut has_more = cursor.goto_first_child_for_byte(shown.start.saturating_sub(LONGEST_UNFINISHED_TAG)).is_some();
            while has_more && cursor.node().start_byte() < shown.end {
                let child = cursor.node();
                match child.kind() {
                    "<" | "</" => start = starts_name(rope, child.end_byte()).then_some(child.start_byte()),
                    "tag_name" | "erroneous_end_tag_name" | "Name" | "attribute" | "Attribute" | "attribute_name" => {}
                    "=" | "\"" | "'" | "attribute_value" => {}
                    _ => start = None,
                }
                if let Some(start) = start.filter(|start| *start != child.start_byte()) {
                    parts.push((start..child.end_byte(), "tag.whole"));
                }
                has_more = cursor.goto_next_sibling();
            }
        }
        _ => return None,
    }
    Some(parts)
}

/// Whether a tag's name is at a byte.
fn starts_name(rope: &Rope, at: usize) -> bool {
    let first = rope.get_byte_slice(at..).and_then(|rest| rest.chars().next());
    first.is_some_and(|c| c.is_alphabetic() || matches!(c, '_' | ':'))
}

/// `<!DOCTYPE`, the words and strings after it and `>`.
fn doctype_words(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        rest = rest.trim_start();
        let first = rest.chars().next()?;
        let len = match first {
            '"' | '\'' => rest[1..].find(first).map_or(rest.len(), |end| end + 2),
            '>' => 1,
            _ => rest.find(|c: char| c.is_whitespace() || matches!(c, '>' | '"' | '\'')).unwrap_or(rest.len()),
        };
        let (word, after) = rest.split_at(len);
        rest = after;
        Some(word)
    })
}

/// The element that a node is right in.
pub(crate) fn element_around(node: Node) -> Option<Node> {
    let parent = node.parent()?;
    let parent = if parent.kind() == "content" { parent.parent()? } else { parent };
    is_element(parent).then_some(parent)
}

/// The name of an element, in lower case.
pub(crate) fn element_name(rope: &Rope, element: Node) -> String {
    let name = opening(element).and_then(name);
    name.map(|name| rope.byte_slice(name.byte_range()).to_string().to_lowercase()).unwrap_or_default()
}

impl Syntax {
    /// Whether an element starts at a byte.
    pub fn starts_element(&self, at: usize) -> bool {
        let leaf = self.tree().and_then(|tree| tree.root_node().descendant_for_byte_range(at, at + 1));
        let around = std::iter::successors(leaf, |node| node.parent()).take_while(|node| node.start_byte() == at);
        around.into_iter().any(is_element)
    }
}
