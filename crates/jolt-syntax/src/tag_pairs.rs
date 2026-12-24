// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community, for HTML, XML and JSX:
// - xml/xml-common/src/com/intellij/xml/impl/XmlBraceMatcher.java
// - xml/impl/src/com/intellij/codeInsight/daemon/impl/tagTreeHighlighting/XmlTagTreeHighlightingPass.java
// - xml/xml-analysis-impl/src/com/intellij/codeInsight/daemon/impl/tagTreeHighlighting/XmlTagTreeHighlightingUtil.java
// - platform/platform-impl/src/com/intellij/xml/breadcrumbs/PsiFileBreadcrumbsCollector.java

//! What belongs together at a place in a text with tags: the brackets of an element, and the tags to highlight.

use std::ops::Range;

use ropey::Rope;
use tree_sitter::Node;

use crate::markup;
use crate::{Syntax, TagPart, Tags};

/// Attribute values with quotes, in HTML and XML.
const VALUE_KINDS: &[&str] = &["quoted_attribute_value", "AttValue"];

/// A bracket of a tag, a quote around a value or an end of `CDATA`. Ranges are of bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagBracket {
    pub range: Range<usize>,
    pub is_opening: bool,
    /// The one it goes with, if that is there.
    pub other: Option<Range<usize>>,
}

/// An element's tags, as far as they are highlighted: `<a` or `<a>`, and `</a>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagPair {
    pub start: Option<Range<usize>>,
    pub end: Option<Range<usize>>,
}

/// An element, or an end tag that belongs to none.
#[derive(Clone)]
struct Element {
    range: Range<usize>,
    start: Option<TagPart>,
    end: Option<TagPart>,
}

impl TagPart {
    fn first_bracket(&self) -> Range<usize> {
        self.range.start..self.range.start + 1
    }

    /// `>` or `/>`.
    fn last_bracket(&self, rope: &Rope) -> Option<Range<usize>> {
        let end = self.range.end;
        self.is_ended.then(|| if self.has_slash(rope) { end - 2..end } else { end - 1..end })
    }

    /// Whether it is `<a/>`.
    fn has_slash(&self, rope: &Rope) -> bool {
        self.is_whole && self.range.len() > 2 && rope.get_byte(self.range.end - 2) == Some(b'/')
    }
}

impl Element {
    /// Its tag that a byte is in.
    fn tag_at(&self, at: usize) -> Option<&TagPart> {
        [&self.start, &self.end].into_iter().flatten().find(|tag| tag.range.contains(&at))
    }

    /// `getTagRanges`.
    fn pair(&self, rope: &Rope) -> TagPair {
        let start = self.start.as_ref().map(|tag| {
            let end = tag.name_range.end;
            let is_followed = tag.last_bracket(rope).is_some_and(|last| last == (end..end + 1));
            tag.range.start..end + usize::from(is_followed)
        });
        TagPair { start, end: self.end.as_ref().filter(|tag| tag.is_ended).map(|tag| tag.range.clone()) }
    }
}

fn ancestors(node: Node) -> impl Iterator<Item = Node> {
    std::iter::successors(Some(node), |node| node.parent())
}

impl Tags {
    /// `Syntax::elements_at`, by its own reading of the text.
    fn elements_at(&self, at: usize) -> Vec<Element> {
        let element = |tag: &TagPart| {
            if tag.is_end {
                return tag.pair.is_none().then(|| Element { range: tag.range.clone(), start: None, end: Some(tag.clone()) });
            }
            let end = tag.pair.map(|end| &self.parts[end]);
            let until = if tag.is_whole { tag.range.end } else { end.map_or(tag.until, |end| end.range.end) };
            Some(Element { range: tag.range.start..until, start: Some(tag.clone()), end: end.cloned() })
        };
        self.parts.iter().rev().filter_map(element).filter(|element| element.range.contains(&at)).collect()
    }
}

impl Syntax {
    fn leaf_at(&self, at: usize) -> Option<Node<'_>> {
        let leaf = self.tree()?.root_node().descendant_for_byte_range(at, at + 1)?;
        (leaf.end_byte() > at).then_some(leaf)
    }

    /// The elements that a byte is in, the innermost first.
    fn elements_at(&self, rope: &Rope, at: usize) -> Vec<Element> {
        // One unfinished tag, and the tree of XML has no elements.
        if self.language().name == "xml"
            && let Some(parsed) = self.parsed.get().filter(|parsed| parsed.tree.root_node().has_error())
            && let Some(tags) = parsed.tags.get_or_init(|| self.tags(rope))
        {
            return tags.elements_at(at);
        }
        let part = |tag: Option<Node>| tag.map(|tag| self.tag_part(rope, tag));
        let element = |node: Node| {
            if markup::is_element(node) {
                let (start, end) = (part(markup::opening(node)), part(markup::closing(node)));
                return Some(Element { range: node.byte_range(), start, end });
            }
            let is_alone = markup::tag(node).is_some() && !node.parent().is_some_and(markup::is_element);
            let tag = is_alone.then(|| self.tag_part(rope, node)).filter(|tag| tag.is_end)?;
            Some(Element { range: node.byte_range(), start: None, end: Some(tag) })
        };
        self.leaf_at(at).into_iter().flat_map(ancestors).filter_map(element).filter(|element| element.range.contains(&at)).collect()
    }

    /// A value with its quotes or a `CDATA` section that a byte is in: its first and its last bracket.
    fn brackets_of_text(&self, at: usize) -> Option<(Range<usize>, Range<usize>)> {
        if !self.language().is_markup() {
            return None;
        }
        let node = ancestors(self.leaf_at(at)?).take(3).find(|node| node.kind() == "CDSect" || VALUE_KINDS.contains(&node.kind()))?;
        let (start, end) = (node.start_byte(), node.end_byte());
        if node.kind() == "CDSect" {
            return Some((node.child(0)?.byte_range(), end - 3..end));
        }
        (end > start + 1).then(|| (start..start + 1, end - 1..end))
    }

    /// The bracket that a byte is in. `</` and the `>` of a start tag aren't any, but for elements without an end.
    pub fn tag_bracket(&self, rope: &Rope, at: usize) -> Option<TagBracket> {
        let of_text = self.brackets_of_text(at);
        let elements = if of_text.is_none() { self.elements_at(rope, at) } else { Vec::new() };
        let of_element = elements.into_iter().find(|element| element.tag_at(at).is_some()).map(|element| {
            let end = if element.start.as_ref().is_some_and(|tag| tag.is_whole) { &element.start } else { &element.end };
            (element.start.as_ref().map(TagPart::first_bracket), end.as_ref().and_then(|tag| tag.last_bracket(rope)))
        });
        let (first, last) = of_text.map(|(first, last)| (Some(first), Some(last))).or(of_element)?;
        let is_opening = first.as_ref().is_some_and(|first| first.contains(&at));
        let (own, other) = if is_opening { (first, last) } else { (last, first) };
        Some(TagBracket { range: own.filter(|own| own.contains(&at))?, is_opening, other })
    }

    /// Where the innermost element, value or `CDATA` starts that a byte is in, not one starting there.
    pub fn bracket_around(&self, rope: &Rope, at: usize) -> Option<usize> {
        let element = self.elements_at(rope, at).into_iter().filter(|element| element.start.is_some()).map(|element| element.range.start);
        let text = self.brackets_of_text(at).map(|(first, _)| first.start);
        element.chain(text).filter(|start| *start < at).max()
    }

    /// The names in both tags of the element whose name a byte is in or at the edge of, or the attribute's name there.
    pub fn tag_names_at(&self, rope: &Rope, at: usize) -> Vec<Range<usize>> {
        let places = || [Some(at), at.checked_sub(1)].into_iter().flatten();
        let names = places().find_map(|at| {
            let element = self.elements_at(rope, at).into_iter().find(|element| element.tag_at(at).is_some())?;
            let names = [element.start, element.end].into_iter().flatten().map(|tag| tag.name_range).collect::<Vec<_>>();
            names.iter().any(|name| name.contains(&at)).then_some(names)
        });
        let attribute = || {
            let is_name = |leaf: &Node| leaf.parent().is_some_and(|parent| markup::is_attribute(parent) && parent.child(0) == Some(*leaf));
            places().filter_map(|at| self.leaf_at(at)).find(is_name).filter(|_| self.language().is_markup())
        };
        names.unwrap_or_else(|| attribute().into_iter().map(|name| name.byte_range()).collect())
    }

    /// The tags to highlight for a caret, the innermost element's first. Those of all the elements around it if some of them
    /// have the same name, or the ones of the tag it is at.
    pub fn highlighted_tags(&self, rope: &Rope, at: usize) -> Vec<TagPair> {
        let elements_at = |at: usize| {
            let mut elements = self.elements_at(rope, at);
            elements.retain(|element| element.start.is_some());
            elements
        };
        // `findStartElement`: the one before, if it is further in.
        let before = (0..at).rev().find(|at| !matches!(rope.byte(*at), b' ' | b'\t')).or(at.checked_sub(1));
        let (here, left) = (elements_at(at), before.map(elements_at).unwrap_or_default());
        let is_left = match (left.first(), here.first()) {
            (Some(left), Some(here)) => {
                here.range != left.range && here.range.start <= left.range.start && left.range.end <= here.range.end
            }
            (left, _) => left.is_some(),
        };
        let around = if is_left { left } else { here };
        let mut names = std::collections::HashSet::new();
        if around.iter().any(|element| !names.insert(element.start.as_ref().map(|tag| &tag.name))) {
            return around.iter().map(|element| element.pair(rope)).collect();
        }
        // `isTagStartOrEnd`.
        let of_tag_at = |at: usize| {
            let element = elements_at(at).into_iter().find(|element| element.tag_at(at).is_some())?;
            let tag = element.tag_at(at)?;
            let first = tag.first_bracket();
            let first = first.start..first.end + usize::from(tag.is_end);
            let last = tag.last_bracket(rope).filter(|_| !tag.has_slash(rope));
            let is_part = first.contains(&at) || tag.name_range.contains(&at) || last.is_some_and(|last| last.contains(&at));
            is_part.then(|| element.pair(rope))
        };
        of_tag_at(at).or_else(|| of_tag_at(at.checked_sub(1)?)).into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Language;

    fn parsed(name: &str, text: &str) -> (Syntax, Rope, usize) {
        let at = text.find('|').unwrap();
        let rope = Rope::from_str(&text.replace('|', ""));
        let syntax = Syntax::new(Language::for_path(std::path::Path::new(name)).unwrap());
        assert!(syntax.parse(&rope, None));
        (syntax, rope, at)
    }

    #[test]
    fn brackets_go_with_those_of_the_other_tag() {
        let other = |name: &str, text: &str| {
            let (syntax, rope, at) = parsed(name, text);
            let bracket = syntax.tag_bracket(&rope, at)?;
            Some((bracket.is_opening, bracket.other.map(|other| other.start)))
        };
        for name in ["a.html", "a.xml"] {
            assert_eq!(other(name, "|<a b=\"c\">d</a>"), Some((true, Some(13))), "{name}");
            assert_eq!(other(name, "<a b=\"c\">d</a|>"), Some((false, Some(0))), "{name}");
            assert_eq!(other(name, "<a b=\"c\"|>d</a>"), None, "{name}");
            assert_eq!(other(name, "<a b=\"c\">d|</a>"), None, "{name}");
            assert_eq!(other(name, "<a b=|\"c\">d</a>"), Some((true, Some(7))), "{name}");
            assert_eq!(other(name, "<a b=\"c|\">d</a>"), Some((false, Some(5))), "{name}");
            assert_eq!(other(name, "<a>|<b/></a>"), Some((true, Some(5))), "{name}");
            assert_eq!(other(name, "<a><b/|></a>"), Some((false, Some(3))), "{name}");
        }
        assert_eq!(other("a.html", "<a><br|></a>"), Some((false, Some(3))));
        assert_eq!(other("a.xml", "<a>|<![CDATA[b]]></a>"), Some((true, Some(13))));
        assert_eq!(other("a.jsx", "a = |<b>c</b>;"), Some((true, Some(11))));
        assert_eq!(other("a.jsx", "a = b |< c;"), None);
    }

    #[test]
    fn tags_at_the_caret_are_highlighted() {
        let tags = |name: &str, text: &str| {
            let (syntax, rope, at) = parsed(name, text);
            let shown = |range: Option<Range<usize>>| range.map(|range| rope.byte_slice(range).to_string()).unwrap_or_default();
            let pairs = syntax.highlighted_tags(&rope, at).into_iter();
            pairs.map(|pair| format!("{} {}", shown(pair.start), shown(pair.end))).collect::<Vec<_>>()
        };
        for name in ["a.html", "a.xml", "a.jsx"] {
            assert_eq!(tags(name, "<a>|<b>c</b></a>"), ["<b> </b>"], "{name}");
            assert_eq!(tags(name, "<a><b>c</b>|</a>"), ["<a> </a>"], "{name}");
            assert_eq!(tags(name, "<a><b>c|d</b></a>"), [""; 0], "{name}");
            assert_eq!(tags(name, "<a><b d=\"e\">|c</b></a>"), ["<b </b>"], "{name}");
            assert_eq!(tags(name, "<a><b><a>c|d</a></b></a>"), ["<a> </a>", "<b> </b>", "<a> </a>"], "{name}");
        }
        assert_eq!(tags("a.html", "<p><b|r></p>"), ["<br> "]);
        assert_eq!(tags("a.html", "<P><p>a|</p></P>"), ["<p> </p>"]);
        // While a tag is being written.
        assert_eq!(tags("a.xml", "<a>\n <b>|\n</a>"), ["<b> "]);
        assert_eq!(tags("a.xml", "<a>\n <b>\n</a|>"), ["<a> </a>"]);
        assert_eq!(tags("a.xml", "<a>\n <a>|\n</a>"), ["<a> </a>", "<a> "]);
        assert_eq!(tags("a.xml", "<a>\n <b|\n</a>"), ["<b "]);
        assert_eq!(tags("a.xml", "<a>\n </b|>\n</a>"), [""; 0]);
        let names = |name: &str, text: &str| {
            let (syntax, rope, at) = parsed(name, text);
            syntax.tag_names_at(&rope, at).into_iter().map(|name| name.start).collect::<Vec<_>>()
        };
        for name in ["a.html", "a.xml", "a.jsx"] {
            assert_eq!(names(name, "<a><b| c=\"d\">e</b></a>"), [4, 15], "{name}");
            assert_eq!(names(name, "<a><b c=\"d\">e</|b></a>"), [4, 15], "{name}");
            assert_eq!(names(name, "<a><b c|=\"d\">e</b></a>"), if name == "a.jsx" { vec![] } else { vec![6] }, "{name}");
            assert_eq!(names(name, "<a><b c=|\"d\">e</b></a>"), [0; 0], "{name}");
            assert_eq!(names(name, "<a><|b/></a>"), [4], "{name}");
        }
    }
}
