//! The tags of HTML, XML and JSX, for whose parts each grammar has names of its own.

use std::ops::Range;

use ropey::Rope;
use tree_sitter::Node;

use crate::{Language, Syntax};

/// HTML elements without contents, which have no end tag.
pub(crate) const VOID_ELEMENTS: &[&str] =
    &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"];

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
