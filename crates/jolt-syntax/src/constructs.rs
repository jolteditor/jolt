// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community, for syntax trees of any language:
// - java/java-frontback-impl/src/com/intellij/codeInsight/highlighting/JavaBraceMatcher.java
// - java/java-frontback-impl/src/com/intellij/codeInsight/hint/ClassDeclarationRangeHandler.java
// - java/java-frontback-impl/src/com/intellij/codeInsight/hint/ClassInitializerDeclarationRangeHandler.java
// - java/java-frontback-impl/src/com/intellij/codeInsight/hint/LambdaDeclarationRangeHandler.java
// - java/java-frontback-impl/src/com/intellij/codeInsight/hint/MethodDeclarationRangeHandler.java
// - java/java-psi-impl/src/com/intellij/codeInsight/folding/impl/JavaFrontendFoldings.java
// - python/python-code-insight/src/com/jetbrains/python/codeInsight/PyDeclarationRangeHandler.java
// - xml/impl/src/com/intellij/codeInsight/hint/TagDeclarationRangeHandler.java

//! Where what brackets belong to starts, and declarations without their bodies: what the hints over an editor show of what is
//! scrolled out of view.

use std::ops::Range;

use ropey::Rope;
use tree_sitter::Node;

use crate::elements::{self, brackets, child, is_attached, is_comment, near};
use crate::markup::{self, Tag, is_element};
use crate::scopes::is_lambda;
use crate::separators::{Declared, declared_as};
use crate::unwrapping::is_root;
use crate::{Syntax, for_each_tree_in};

impl Syntax {
    /// `PairedBraceMatcher.getCodeConstructStart`, by Java's rules in any language: the start of the declaration or the statement
    /// with the block whose opening bracket is at a byte, or else the bracket's own place.
    pub fn construct_start(&self, rope: &Rope, at: usize) -> usize {
        let mut start = None;
        for_each_tree_in(self, rope, &(at..at + 1), |language, tree| {
            let bracket = tree.root_node().descendant_for_byte_range(at, at + 1).filter(|node| node.kind() == "{");
            let block = bracket.and_then(|bracket| bracket.parent());
            let owner = block.and_then(|block| if is_type_or_function(block, language) { Some(block) } else { block.parent() });
            start = start.or(owner.and_then(|owner| construct(owner, language, rope)));
        });
        start.unwrap_or(at)
    }

    /// Where the element starts that a fold is a part of (`FoldingDescriptor.getElement`): the whole declaration for a body, with
    /// the comments above it.
    pub fn folded_start(&self, rope: &Rope, fold: Range<usize>) -> usize {
        let text = |at: usize| rope.get_byte(at);
        let mut start = fold.start;
        for_each_tree_in(self, rope, &fold, |language, tree| {
            let Some(folded) = tree.root_node().descendant_for_byte_range(fold.start, fold.end) else { return };
            let is_body = |node: &Node| node.byte_range() == fold && !is_type_or_function(*node, language);
            let owner = if is_body(&folded) { folded.parent() } else { Some(folded) };
            let is_owner = |node: &Node| !is_root(*node) && (is_declaration(*node, language) || is_element(*node));
            let Some(owner) = owner.filter(is_owner) else { return };
            let mut first = around(owner);
            while let Some(above) = first.prev_named_sibling().filter(|above| is_attached(*above) && near(*above, first, &text)) {
                first = above;
            }
            start = start.min(first.start_byte());
        });
        start
    }

    /// The types, functions and elements around a byte without their bodies, from the innermost out
    /// (`DeclarationRangeUtil.getPossibleDeclarationAtRange`).
    pub fn declarations(&self, rope: &Rope, at: usize) -> Vec<Range<usize>> {
        let mut found = Vec::new();
        for_each_tree_in(self, rope, &(at..at), |language, tree| {
            let innermost = tree.root_node().descendant_for_byte_range(at, at);
            let mut of_tree: Vec<_> = std::iter::successors(innermost, |node| node.parent())
                .filter(|node| !is_root(*node))
                .filter_map(|node| {
                    if is_element(node) {
                        let mut cursor = node.walk();
                        let tag = node.children(&mut cursor).find(|child| matches!(markup::tag(*child), Some(Tag::Start)));
                        return Some(tag.unwrap_or(node).byte_range());
                    }
                    is_declaration(node, language).then(|| declaration(node, rope))
                })
                .collect();
            // Those of code in a page are in the page's.
            of_tree.append(&mut found);
            found = of_tree;
        });
        found
    }
}

fn is_type_or_function(node: Node, language: &str) -> bool {
    matches!(declared_as(node, language), Some(Declared::Type | Declared::Function))
}

fn is_declaration(node: Node, language: &str) -> bool {
    is_type_or_function(node, language) || is_lambda(node) || node.kind() == "static_initializer"
}

/// `export`, a template's parameters and decorators are in a declaration.
fn around(node: Node) -> Node {
    let is_around =
        |node: &Node| matches!(node.kind(), "decorated_definition" | "export_statement" | "template_declaration" | "ambient_declaration");
    std::iter::successors(Some(node), |node| node.parent().filter(is_around)).last().unwrap_or(node)
}

/// The start of what a block is in, but for lambdas, `catch` and the like.
fn construct(owner: Node, language: &str, rope: &Rope) -> Option<usize> {
    if is_type_or_function(owner, language) || owner.kind() == "static_initializer" {
        return Some(declaration(owner, rope).start);
    }
    let is_statement = |node: Node| {
        let kind = node.kind();
        let conditions = ["if_expression", "match_expression", "loop_expression", "while_expression", "for_expression"];
        // Java's `switch` with a value is none.
        kind.ends_with("_statement") && kind != "expression_statement"
            || conditions.contains(&kind)
            || kind == "for_range_loop"
            || kind == "switch_expression" && node.parent().is_some_and(elements::has_statements)
    };
    match owner.kind() {
        "else_clause" | "finally_clause" => owner.parent().filter(|owner| is_statement(*owner)).map(|owner| owner.start_byte()),
        _ => is_statement(owner).then(|| owner.start_byte()),
    }
}

/// `DeclarationRangeHandler`: a declaration up to its body. A lambda's parameters.
fn declaration(node: Node, rope: &Rope) -> Range<usize> {
    let parameters = || node.child_by_field_name("parameters").or_else(|| node.child_by_field_name("parameter"));
    if is_lambda(node)
        && let Some(parameters) = parameters()
    {
        return parameters.byte_range();
    }
    let mut cursor = node.walk();
    let body = node
        .child_by_field_name("body")
        .or_else(|| child(node, &["class_body"]))
        .or_else(|| node.named_children(&mut cursor).find(|child| brackets(*child).is_some_and(|(open, _)| open.kind() == "{")));
    let start = around(node).start_byte();
    match body {
        Some(body) => {
            let before = std::iter::successors(body.prev_sibling(), |node| node.prev_sibling()).find(|node| !is_comment(*node));
            start..before.map_or(body.start_byte(), |before| before.end_byte()).max(start)
        }
        None => start..elements::range(node, &|at| rope.get_byte(at)).end,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(language: &str, text: &str) -> (Rope, Syntax) {
        let rope = Rope::from_str(text);
        let syntax = Syntax::new(crate::Language::named(language).unwrap());
        assert!(syntax.parse(&rope, None));
        (rope, syntax)
    }

    /// What starts at the bracket marked with `|` goes back to.
    fn constructs(language: &str, text: &str) -> String {
        let at = text.find('|').unwrap();
        let text = text.replacen('|', "", 1);
        let (rope, syntax) = parsed(language, &text);
        let start = syntax.construct_start(&rope, at);
        text[start..].split(['\n', ' ']).next().unwrap().to_owned()
    }

    #[test]
    fn starts_of_constructs() {
        let class = |body: &str| format!("class A {{\n  /** Doc. */\n  @Deprecated\n  void f(int a,\n         int b) {body}\n}}\n");
        assert_eq!(constructs("java", &class("|{ }")), "@Deprecated");
        assert_eq!(constructs("java", &class("{ if (a) |{ g(); } }")), "if");
        assert_eq!(constructs("java", &class("{ if (a) { g(); } else |{ h(); } }")), "if");
        assert_eq!(constructs("java", &class("{ try { g(); } catch (E e) |{ h(); } }")), "{");
        assert_eq!(constructs("java", &class("{ try { g(); } finally |{ h(); } }")), "try");
        assert_eq!(constructs("java", &class("{ switch (a) |{ case 1: h(); } }")), "switch");
        assert_eq!(constructs("java", &class("{ run(() -> |{ h(); }); }")), "{");
        assert_eq!(constructs("java", "public final class A |{ }"), "public");
        assert_eq!(constructs("rust", "/// Doc.\npub fn f()\nwhere\n    T: U,\n|{ }"), "pub");
        assert_eq!(constructs("rust", "fn f() { match a\n|{ } }"), "match");
        assert_eq!(constructs("javascript", "export function f() |{ }"), "export");
        assert_eq!(constructs("json", "{\"a\":\n|{ } }"), "{");
        assert_eq!(constructs("html", "<script>\nfunction f() |{ }\n</script>"), "function");
    }

    #[test]
    fn starts_of_folded_elements() {
        let start = |language: &str, text: &str, fold: Range<usize>| {
            let (rope, syntax) = parsed(language, text);
            text[syntax.folded_start(&rope, fold)..].lines().next().unwrap().trim().to_owned()
        };
        let body = |text: &str, from: &str, to: &str| text.find(from).unwrap()..text.rfind(to).unwrap() + to.len();
        let java = "class A {\n  /** Doc. */\n  void f() {\n    if (a) {\n      g();\n    }\n  }\n}";
        assert_eq!(start("java", java, java.find("{\n    if").unwrap()..java.find("}\n}").unwrap() + 1), "/** Doc. */");
        assert_eq!(start("java", java, java.find("{\n      g").unwrap()..java.find("}\n  }").unwrap() + 1), "{");
        assert_eq!(start("java", java, body(java, "{\n  /**", "}")), "class A {");
        let rust = "#[test]\nfn f() {\n    g();\n}";
        assert_eq!(start("rust", rust, body(rust, "{", "}")), "#[test]");
        let python = "@a\ndef f(b):\n    c()\n    d()\n";
        assert_eq!(start("python", python, body(python, "\n    c", "d()")), "@a");
    }

    #[test]
    fn declarations_without_bodies() {
        let around = |language: &str, text: &str| {
            let at = text.find('|').unwrap();
            let text = text.replacen('|', "", 1);
            let (rope, syntax) = parsed(language, &text);
            syntax.declarations(&rope, at).into_iter().map(|range| text[range].to_owned()).collect::<Vec<_>>()
        };
        let java = "public class A implements B {\n  int x = 1;\n  @C\n  void f(int a)\n    throws D {\n    g(b -> { h(|); });\n  }\n}";
        assert_eq!(around("java", java), ["b", "@C\n  void f(int a)\n    throws D", "public class A implements B"]);
        assert_eq!(around("rust", "impl A for B {\n    fn f() -> C { | }\n}"), ["fn f() -> C", "impl A for B"]);
        assert_eq!(around("python", "class A(B):\n    @c\n    def f(self):\n        |pass\n"), ["@c\n    def f(self):", "class A(B):"]);
        assert_eq!(around("html", "<div a=\"b\">\n<p>c|</p></div>"), ["<p>", "<div a=\"b\">"]);
        assert_eq!(around("json", "{ \"a\": | 1 }"), Vec::<String>::new());
    }
}
