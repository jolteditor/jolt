//! What an editor has to know of a language to help with typing: where its strings and comments are, its quotes, how it
//! writes comments and indents. In place of IntelliJ's lexers, `QuoteHandler`, `Commenter` and code style of each language.

use std::ops::Range;

use ropey::Rope;
use tree_sitter::Node;

use crate::{Language, Syntax};

/// How a language is typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Typing {
    /// The quotes that come in pairs.
    pub quotes: &'static str,
    /// The starts of comments to the line's end, longer ones first.
    pub line_comments: &'static [&'static str],
    /// The one to comment lines with.
    pub line_comment: Option<&'static str>,
    pub block_comment: Option<(&'static str, &'static str)>,
    /// How a comment's start and end are written in another comment; none if the outer one is split around it.
    pub nested_comment: Option<(&'static str, &'static str)>,
    /// Lines are commented at their indentation with a space after the sign, not in the first column.
    pub comment_indented: bool,
    /// `/**` comments whose lines start with an asterisk.
    pub doc_comments: bool,
    /// Columns of a level, and whether they are written as a tab.
    pub indent: usize,
    pub tabs: bool,
    /// Columns of a tab.
    pub tab: usize,
    /// How many levels a line in open parentheses goes in.
    pub continuation: usize,
    /// What joins the halves of a string broken in two, where they can be.
    pub string_break: Option<&'static str>,
    /// A block starts after a colon and ends by the indentation.
    pub colon_blocks: bool,
}

const C_LIKE: Typing = Typing {
    quotes: "\"'",
    line_comments: &["//"],
    line_comment: Some("//"),
    block_comment: Some(("/*", "*/")),
    nested_comment: None,
    comment_indented: false,
    doc_comments: true,
    indent: 4,
    tabs: false,
    tab: 4,
    continuation: 1,
    string_break: None,
    colon_blocks: false,
};
const HASH: Typing = Typing { line_comments: &["#"], line_comment: Some("#"), block_comment: None, doc_comments: false, ..C_LIKE };
const MARKUP: Typing = Typing {
    quotes: "\"",
    line_comments: &[],
    line_comment: None,
    block_comment: Some(("<!--", "-->")),
    nested_comment: Some(("&lt;!&ndash;", "&ndash;&gt;")),
    doc_comments: false,
    ..C_LIKE
};

impl Language {
    pub fn typing(&self) -> Typing {
        match self.name {
            // A single quote is a lifetime's as often as a character's.
            // rustfmt and gofmt keep comments with their code.
            "rust" => Typing { comment_indented: true, quotes: "\"", line_comments: &["///", "//!", "//"], ..C_LIKE },
            "c" | "cpp" => Typing { string_break: Some(""), ..C_LIKE },
            "java" => Typing { continuation: 2, string_break: Some(" +"), ..C_LIKE },
            "javascript" | "typescript" | "tsx" => Typing { quotes: "\"'`", string_break: Some(" +"), ..C_LIKE },
            "go" => Typing { comment_indented: true, quotes: "\"'`", doc_comments: false, tabs: true, string_break: Some(" +"), ..C_LIKE },
            "c_sharp" => Typing { string_break: Some(" +"), line_comments: &["///", "//"], ..C_LIKE },
            "php" => Typing { line_comments: &["//", "#"], ..C_LIKE },
            "css" => Typing { line_comments: &[], line_comment: None, ..C_LIKE },
            "json" => Typing { quotes: "\"'", indent: 2, continuation: 4, ..C_LIKE },
            "python" => Typing { line_comment: Some("# "), colon_blocks: true, ..HASH },
            "yaml" => Typing { colon_blocks: true, indent: 2, ..HASH },
            "ruby" => Typing { quotes: "\"'`", indent: 2, ..HASH },
            // `ShLanguageCodeStyleSettingsProvider.customizeDefaults`.
            "bash" => Typing { quotes: "\"'`", indent: 2, tab: 2, ..HASH },
            "toml" => HASH,
            "html" | "xml" => MARKUP,
            "markdown" | "markdown_inline" => Typing { quotes: "", nested_comment: None, ..MARKUP },
            _ => Typing { quotes: "", line_comments: &[], line_comment: None, block_comment: None, doc_comments: false, ..C_LIKE },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Literal {
    String,
    Comment,
}

/// Whether a node is a whole string, character or comment; its grammars' names for them.
pub(crate) fn literal(node: Node) -> Option<Literal> {
    if !node.is_named() {
        return None;
    }
    let kind = node.kind();
    if kind.contains("comment") || kind == "Comment" {
        return Some(Literal::Comment);
    }
    let strings = ["string", "char_literal", "character_literal", "rune_literal", "quote_scalar", "block_scalar", "heredoc_body", "quoted"];
    if matches!(kind, "AttValue" | "PubidLiteral" | "SystemLiteral" | "EntityValue") {
        return Some(Literal::String);
    }
    // A plain scalar of YAML is no literal.
    (kind != "string_scalar" && (kind == "regex" || strings.iter().any(|name| kind.contains(name)))).then_some(Literal::String)
}

/// Whether a node in a string is code.
pub(crate) fn is_interpolation(node: Node) -> bool {
    matches!(node.kind(), "interpolation" | "template_substitution" | "command_substitution")
}

impl Syntax {
    /// The strings, characters and comments that touch the bytes `range`, in order and whole, without the code in them.
    pub fn literals(&self, rope: &Rope, range: Range<usize>) -> Vec<(Range<usize>, Literal)> {
        let mut found = Vec::new();
        if let Some(tree) = self.tree() {
            collect(tree.root_node(), &range, &mut found);
        }
        found.retain(|(literal, _)| literal.end <= rope.len_bytes());
        found
    }

    /// The escapes in strings that touch the bytes `range`.
    pub fn escapes(&self, range: Range<usize>) -> Vec<Range<usize>> {
        let mut found = Vec::new();
        let mut open: Vec<Node> = self.tree().map(|tree| tree.root_node()).into_iter().collect();
        while let Some(node) = open.pop() {
            if node.kind().contains("escape") {
                found.push(node.byte_range());
            } else {
                let mut cursor = node.walk();
                open.extend(node.children(&mut cursor).filter(|child| child.start_byte() < range.end && child.end_byte() > range.start));
            }
        }
        found
    }

    /// Whether the bytes on both sides of `byte` are of one token, a literal being one.
    pub fn is_within_token(&self, byte: usize) -> bool {
        let node = self.tree().and_then(|tree| tree.root_node().descendant_for_byte_range(byte.saturating_sub(1), byte + 1));
        node.is_none_or(|node| node.child_count() == 0 || literal(node).is_some())
    }

    /// Whether the `<` or `>` at a byte is a bracket around types, not a comparison, an arrow or part of a tag.
    pub fn is_type_bracket(&self, byte: usize) -> bool {
        let node = self.tree().and_then(|tree| tree.root_node().descendant_for_byte_range(byte, byte + 1));
        let Some(parent) = node.filter(|node| matches!(node.kind(), "<" | ">")).and_then(|node| node.parent()) else { return false };
        let kinds = ["type_argument", "type_parameter", "template_argument", "template_parameter", "bracketed_type"];
        kinds.iter().any(|kind| parent.kind().contains(kind))
    }
}

pub(crate) fn collect(node: Node, range: &Range<usize>, found: &mut Vec<(Range<usize>, Literal)>) {
    let Some(kind) = literal(node) else {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            if child.start_byte() > range.end {
                break;
            }
            if child.end_byte() >= range.start {
                collect(child, range, found);
            }
        }
        return;
    };
    let mut from = node.start_byte();
    let mut cursor = node.walk();
    for child in node.children(&mut cursor).filter(|child| is_interpolation(*child)) {
        found.push((from..child.start_byte(), kind));
        collect(child, range, found);
        from = child.end_byte();
    }
    found.push((from..node.end_byte(), kind));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn literals(name: &str, text: &str) -> Vec<String> {
        let rope = Rope::from_str(text);
        let syntax = Syntax::new(Language::for_path(Path::new(name)).unwrap());
        assert!(syntax.parse(&rope, None));
        let kind = |kind| if kind == Literal::Comment { "comment " } else { "" };
        syntax.literals(&rope, 0..text.len()).into_iter().map(|(range, literal)| format!("{}{}", kind(literal), &text[range])).collect()
    }

    #[test]
    fn brackets_around_types_are_told_from_comparisons() {
        let brackets = |name: &str, text: &str| {
            let rope = Rope::from_str(text);
            let syntax = Syntax::new(Language::for_path(Path::new(name)).unwrap());
            assert!(syntax.parse(&rope, None));
            let signs = text.match_indices(['<', '>']);
            signs.map(|(at, sign)| if syntax.is_type_bracket(at) { sign } else { "." }).collect::<String>()
        };
        assert_eq!(brackets("a.rs", "fn f<T>(a: Vec<Vec<T>>) -> bool { a < b && b > c }"), "<><<>>...");
        assert_eq!(brackets("a.java", "class A<T> { List<Map<T, T>> a; boolean b = 1 < 2; }"), "<><<>>.");
        assert_eq!(brackets("a.ts", "let a: Map<string, B<C>> = (b) => b < 1;"), "<<>>..");
        assert_eq!(brackets("a.html", "<a></a>"), "....");
    }

    #[test]
    fn strings_and_comments_are_whole() {
        assert_eq!(
            literals("a.rs", "fn f<'a>() { m!(\"(\\\"\", ')'); /* { */ r#\"[\"# } // }\n"),
            ["\"(\\\"\"", "')'", "comment /* { */", "r#\"[\"#", "comment // }"]
        );
        assert_eq!(literals("a.py", "x = f'a{b[\"c\"]}d' # e"), ["f'a", "\"c\"", "d'", "comment # e"]);
        assert_eq!(literals("a.ts", "`a${f('b')}`; /c(/"), ["`a", "'b'", "`", "/c(/"]);
        assert_eq!(literals("a.go", "a := 'b' + \"c\" + `d`"), ["'b'", "\"c\"", "`d`"]);
        assert_eq!(literals("a.json", "{\"a\": \"b\"}"), ["\"a\"", "\"b\""]);
        assert_eq!(literals("a.toml", "a = \"b\" # c"), ["\"b\"", "comment # c"]);
        assert_eq!(literals("a.yaml", "a: \"b\"\nc: 'd' # e"), ["\"b\"", "'d'", "comment # e"]);
        assert_eq!(literals("a.sh", "echo \"a$(b)c\" 'd' # e"), ["\"a", "c\"", "'d'", "comment # e"]);
        assert_eq!(literals("a.java", "char c = '('; String s = \")\"; /** x */"), ["'('", "\")\"", "comment /** x */"]);
        assert_eq!(literals("a.c", "char *c = \"(\"; // x"), ["\"(\"", "comment // x"]);
        assert_eq!(literals("a.css", "a::before { content: \"}\"; } /* x */"), ["\"}\"", "comment /* x */"]);
        assert_eq!(literals("a.cs", "var a = \"(\"; var b = $\"x{c}y\"; // z"), ["\"(\"", "$\"x", "y\"", "comment // z"]);
        assert_eq!(literals("a.rb", "a = \"b#{c}d\" # e"), ["\"b", "d\"", "comment # e"]);
        assert_eq!(literals("a.php", "<?php $a = 'b'; $c = \"d\"; // e"), ["'b'", "\"d\"", "comment // e"]);
        assert_eq!(literals("a.html", "<a href=\"b\"> <!-- c -->"), ["\"b\"", "comment <!-- c -->"]);
    }
}
