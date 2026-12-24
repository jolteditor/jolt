// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/psi/impl/source/resolve/reference/CommentsReferenceContributor.java
// - platform/vcs-impl/src/com/intellij/psi/impl/source/resolve/reference/UrlReferenceContributor.java
// - json/backend/src/com/intellij/json/JsonWebReferenceContributor.java
// - plugins/yaml/backend/src/YAMLWebReferenceContributor.java
// - plugins/sh/backend/src/com/intellij/sh/backend/ShUrlReferenceContributor.java
// - plugins/markdown/core/src/org/intellij/plugins/markdown/lang/references/link/AutoLinkWebReferenceContributor.kt

//! The parts of a text where web addresses lead to their pages: comments and strings, and what is like them in a language.

use std::ops::Range;

use ropey::Rope;
use tree_sitter::Node;

use crate::Syntax;
use crate::typing::{Literal, is_interpolation, literal};

/// How addresses count in a part of a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Addresses {
    /// Each one in it.
    Within,
    /// All of it, if it starts as one.
    Whole,
    /// Each one in it, and those without a protocol; they are colored as links (`MarkdownHighlighterColors.AUTO_LINK`).
    Bare,
}

/// `JsonWebReferenceContributor`: longer strings may be data.
const LONGEST_JSON: usize = 1000;

/// A part of a text by its bytes.
type Part = (Range<usize>, Addresses);

/// Finds the parts of a text.
struct Parts<'a> {
    language: &'static str,
    rope: &'a Rope,
    range: Range<usize>,
    found: Vec<Part>,
}

impl Parts<'_> {
    /// Whether it is an attribute that names a schema, which isn't a page.
    fn names_schema(&self, attribute: Node) -> bool {
        let name = attribute.child(0).and_then(|name| self.rope.get_byte_slice(name.byte_range())).map(|name| name.to_string());
        name.is_some_and(|name| {
            let (prefix, local) = name.split_once(':').unwrap_or(("", &name));
            prefix == "xmlns" || matches!(local, "xmlns" | "schemaLocation" | "noNamespaceSchemaLocation")
        })
    }

    /// The part that a node is, if addresses count in it. An error where they don't count in what is in it either.
    fn part(&self, node: Node) -> Result<Option<Part>, ()> {
        let bytes = node.byte_range();
        let within_quotes = || bytes.start + 1..bytes.end.saturating_sub(1).max(bytes.start + 1);
        Ok(Some(match (self.language, node.kind()) {
            ("json", "string") => {
                let is_value = node.parent().is_some_and(|pair| pair.kind() == "pair" && pair.child_by_field_name("value") == Some(node));
                if !is_value || bytes.len() > LONGEST_JSON {
                    return Err(());
                }
                (within_quotes(), Addresses::Whole)
            }
            ("yaml", kind @ ("plain_scalar" | "double_quote_scalar" | "single_quote_scalar")) => {
                let value = node.parent().filter(|value| value.kind() == "flow_node");
                let pair = value.and_then(|value| value.parent());
                let is_key = pair.is_some_and(|pair| pair.child_by_field_name("key") == value);
                if is_key || node.start_position().row != node.end_position().row {
                    return Err(());
                }
                (if kind == "plain_scalar" { bytes } else { within_quotes() }, Addresses::Whole)
            }
            ("yaml", "block_scalar") | ("bash", "heredoc_body") | ("xml", "doctypedecl") => return Err(()),
            ("markdown", "fenced_code_block" | "indented_code_block") => return Err(()),
            ("xml" | "html", "Attribute" | "attribute") if self.names_schema(node) => return Err(()),
            // Its texts are parts of their own, without the variables between them.
            ("bash", "string") => return Ok(None),
            ("bash", "word" | "string_content") => (bytes, Addresses::Within),
            ("markdown", "inline" | "pipe_table_cell") => (bytes, Addresses::Bare),
            ("markdown", "link_destination") => (bytes, Addresses::Within),
            _ => return Ok(literal(node).map(|_| (bytes, Addresses::Within))),
        }))
    }

    /// Adds the comments in a block of HTML in Markdown.
    fn collect_comments(&mut self, block: Range<usize>) {
        let text = self.rope.get_byte_slice(block.clone()).map(|text| text.to_string()).unwrap_or_default();
        let mut from = 0;
        while let Some(start) = text[from..].find("<!--") {
            let start = from + start;
            from = text[start..].find("-->").map_or(text.len(), |end| start + end);
            self.found.push((block.start + start..block.start + from, Addresses::Within));
        }
    }

    fn collect(&mut self, node: Node) {
        if self.language == "markdown" && node.kind() == "html_block" {
            return self.collect_comments(node.byte_range());
        }
        let Ok(part) = self.part(node) else { return };
        let mut cursor = node.walk();
        let Some((bytes, addresses)) = part else {
            // Files with many lines have as many children.
            let mut has_more = cursor.goto_first_child_for_byte(self.range.start).is_some();
            while has_more && cursor.node().start_byte() < self.range.end {
                self.collect(cursor.node());
                has_more = cursor.goto_next_sibling();
            }
            return;
        };
        // The code in a string isn't part of it.
        let mut from = bytes.start;
        if literal(node) == Some(Literal::String) {
            for child in node.children(&mut cursor).filter(|child| is_interpolation(*child)) {
                self.found.push((from..child.start_byte(), addresses));
                self.collect(child);
                from = child.end_byte();
            }
        }
        self.found.push((from..bytes.end, addresses));
    }
}

impl Syntax {
    /// The parts that touch the bytes `range` where addresses count, in order.
    pub fn address_parts(&self, rope: &Rope, range: Range<usize>) -> Vec<Part> {
        let mut parts = Parts { language: self.language().name, rope, range, found: Vec::new() };
        if let Some(tree) = self.tree() {
            parts.collect(tree.root_node());
        }
        parts.found.retain(|(bytes, _)| bytes.start < bytes.end && bytes.end <= rope.len_bytes());
        parts.found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn parts(name: &str, text: &str) -> Vec<String> {
        let rope = Rope::from_str(text);
        let syntax = Syntax::new(crate::Language::for_path(Path::new(name)).unwrap());
        syntax.parse(&rope, None);
        syntax.address_parts(&rope, 0..text.len()).into_iter().map(|(bytes, _)| text[bytes].to_owned()).collect()
    }

    #[test]
    fn comments_and_strings() {
        assert_eq!(parts("a.rs", "// a\nlet b = \"c\";"), ["// a", "\"c\""]);
        assert_eq!(parts("a.ts", "f(`a${b('c')}d`) /* e */"), ["`a", "'c'", "d`", "/* e */"]);
        assert_eq!(parts("a.toml", "a = \"b\" # c"), ["\"b\"", "# c"]);
    }

    #[test]
    fn values_of_json_and_yaml() {
        assert_eq!(parts("a.json", "{\"a\": \"b\", \"c\": [\"d\"], \"e\": \"\"}"), ["b"]);
        assert_eq!(
            parts("a.yaml", "a: b\nc: 'd' # e\n'f': [g, \"h\"]\ni: j\n  k\nl: &m n\no: |\n  p\nq:\n- r\n"),
            ["b", "d", "# e", "g", "h", "n", "r"]
        );
    }

    #[test]
    fn words_of_shell_scripts() {
        assert_eq!(
            parts("a.sh", "a=b/$c/d\ncurl e \"f$(g h)i $j\" 'k'\ncat <<X\nl\nX\n"),
            ["b/", "/d", "curl", "e", "f", "g", "h", "i ", "'k'", "cat"]
        );
    }

    #[test]
    fn markup() {
        assert_eq!(parts("a.html", "<a xmlns=\"b\" href='c'>d</a><!-- e -->"), ["'c'", "<!-- e -->"]);
        assert_eq!(parts("a.xml", "<!DOCTYPE a SYSTEM \"b\"><a c:schemaLocation=\"d\" e=\"f\"/>"), ["\"f\""]);
        assert_eq!(
            parts("a.md", "# a\n\nb\n\n```\nc\n```\n\n<!-- d -->\n\n<p>e</p>\n<!-- f -->\n\n[f]: g\n"),
            ["a", "b", "<!-- d ", "<!-- f ", "g"]
        );
    }
}
