// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from plugins/markdown/core/src/org/intellij/plugins/markdown/editor/fence/MarkdownBackgroundHighlightingPassFactory.kt.

//! The parts of Markdown's text that differ from the rest of it: those with a background of their own, and links and code.

use std::ops::Range;

use ropey::Rope;
use tree_sitter::Node;

use crate::{Syntax, children_in, embedded_trees, for_each_tree_in};

/// What a background is behind (`MarkdownBackgroundRenderer`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backdrop {
    /// From the column of its opening marker.
    CodeFence,
    BlockQuote,
    CodeSpan,
}

impl Backdrop {
    /// The scheme's key with its color.
    pub fn key(self) -> &'static str {
        match self {
            Self::CodeFence => "MARKDOWN_CODE_FENCE",
            Self::BlockQuote => "MARKDOWN_BLOCK_QUOTE",
            Self::CodeSpan => "MARKDOWN_CODE_SPAN",
        }
    }
}

impl Syntax {
    /// Those that touch the bytes `range`, each where it starts and ends.
    pub fn backdrops(&self, rope: &Rope, range: Range<usize>) -> Vec<(Backdrop, Range<usize>)> {
        let mut found = Vec::new();
        let (Some(tree), "markdown") = (self.tree(), self.language.name) else { return found };
        blocks(tree.root_node(), rope, &range, false, &mut found);
        let Some((parsed, config)) = self.parsed.get().zip(self.language.config()) else { return found };
        for (language, tree) in embedded_trees(config, tree, rope, &range, parsed) {
            if language.name == "markdown_inline" {
                code_spans(tree.root_node(), &range, &mut found);
            }
        }
        found
    }

    /// Whether the character at a byte of Markdown is in a link, a picture, code or a tag
    /// (`MarkdownLinkPastePreProcessor.isInIgnoredContext`). Needs the parsed text.
    pub fn is_in_link_or_code(&self, rope: &Rope, byte: usize) -> bool {
        const MARKUP: [&str; 13] = [
            "code_span",
            "collapsed_reference_link",
            "email_autolink",
            "fenced_code_block",
            "full_reference_link",
            "html_block",
            "html_tag",
            "image",
            "indented_code_block",
            "inline_link",
            "link_reference_definition",
            "shortcut_link",
            "uri_autolink",
        ];
        let mut is_in = false;
        for_each_tree_in(self, rope, &(byte..byte + 1), |language, tree| {
            if matches!(language, "markdown" | "markdown_inline") {
                let mut node = tree.root_node().descendant_for_byte_range(byte, byte + 1);
                while let Some(at) = node {
                    is_in |= MARKUP.contains(&at.kind());
                    node = at.parent();
                }
            }
        });
        is_in
    }
}

fn blocks(node: Node, rope: &Rope, range: &Range<usize>, in_quote: bool, found: &mut Vec<(Backdrop, Range<usize>)>) {
    let is_quote = node.kind() == "block_quote";
    match node.kind() {
        // One quote's covers those in it (`collectBlockQuoteBackground`).
        "block_quote" if !in_quote => found.push((Backdrop::BlockQuote, node.start_byte()..text_end(node, rope))),
        // `collectCodeFenceBackground`.
        "fenced_code_block" => {
            let mut cursor = node.walk();
            let marker = |child: &Node| child.kind() == "fenced_code_block_delimiter";
            let markers: Vec<_> = node.children(&mut cursor).filter(marker).collect();
            if let Some(opening) = markers.first() {
                let end = markers.get(1).map_or_else(|| text_end(node, rope), Node::end_byte);
                found.push((Backdrop::CodeFence, opening.start_byte()..end));
            }
        }
        _ => {}
    }
    for child in children_in(node, range) {
        blocks(child, rope, range, in_quote || is_quote, found);
    }
}

/// `collectCodeSpanBackground`: what is between its signs.
fn code_spans(node: Node, range: &Range<usize>, found: &mut Vec<(Backdrop, Range<usize>)>) {
    if node.kind() == "code_span" {
        let mut cursor = node.walk();
        let signs: Vec<_> = node.children(&mut cursor).filter(|child| child.kind() == "code_span_delimiter").collect();
        if let [opening, .., closing] = &signs[..]
            && opening.end_byte() < closing.start_byte()
        {
            found.push((Backdrop::CodeSpan, opening.end_byte()..closing.start_byte()));
        }
        return;
    }
    children_in(node, range).into_iter().for_each(|child| code_spans(child, range, found));
}

/// The end of a block's last line: the grammar counts the line break, and empty lines after it.
fn text_end(node: Node, rope: &Rope) -> usize {
    let text = rope.byte_slice(node.byte_range());
    let blank = text.bytes_at(text.len_bytes()).reversed().take_while(u8::is_ascii_whitespace).count();
    node.end_byte() - blank
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn behind_fences_quotes_and_code() {
        let text = "A `b` c\n\n> q\n> > r\n\n- x\n  ```rs\n  y\n  ```\n\n```\nopen\n";
        let rope = Rope::from_str(text);
        let syntax = Syntax::new(crate::Language::named("markdown").unwrap());
        assert!(syntax.parse(&rope, None));
        let found = syntax.backdrops(&rope, 0..text.len());
        let found: Vec<_> = found.into_iter().map(|(kind, range)| (kind, &text[range])).collect();
        let expected = [
            (Backdrop::BlockQuote, "> q\n> > r"),
            (Backdrop::CodeFence, "```rs\n  y\n  ```"),
            (Backdrop::CodeFence, "```\nopen"),
            (Backdrop::CodeSpan, "b"),
        ];
        assert_eq!(found, expected);
    }
}
