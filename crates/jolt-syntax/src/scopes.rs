// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community, for syntax trees of any language:
// - platform/platform-impl/src/com/intellij/xml/breadcrumbs/PsiFileBreadcrumbsCollector.java (computeStickyLineInfos)
// - platform/platform-api/src/com/intellij/ui/components/breadcrumbs/StickyLineInfo.java
// - java/java-impl/src/com/intellij/lang/java/JavaBreadcrumbsInfoProvider.java
// - json/backend/src/com/intellij/json/breadcrumbs/JsonBreadcrumbsProvider.java
// - python/python-navigation/src/com/jetbrains/python/breadcrumbs/PyBreadcrumbsInfoProvider.kt
// - xml/impl/src/com/intellij/xml/breadcrumbs/XmlLanguageBreadcrumbsInfoProvider.java
// - plugins/yaml/backend/src/breadcrumbs/YAMLBreadcrumbsInfoProvider.java
// - plugins/markdown/core/src/org/intellij/plugins/markdown/breadcrumbs/MarkdownBreadcrumbsProvider.kt

//! The parts of a file whose first line stays in view while the rest of them is scrolled.

use std::ops::Range;

use ropey::Rope;
use tree_sitter::Node;

use crate::place::has_declarations;
use crate::separators::{Declared, declared_as};
use crate::unwrapping::is_root;
use crate::{Syntax, elements, for_each_tree_in};

/// A part of a file, in bytes: from its name (`PsiElement.getTextOffset`) to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scope {
    pub start: usize,
    pub end: usize,
}

impl Syntax {
    /// Those over several lines that touch `range`, ordered by their starts.
    pub fn scopes(&self, rope: &Rope, range: Range<usize>) -> Vec<Scope> {
        let mut found = Vec::new();
        // `MarkdownBreadcrumbsProvider.acceptStickyElement`: none, nor in its code fences.
        if self.language().of_scopes().is_none() {
            return found;
        }
        let text = |at: usize| rope.get_byte(at);
        for_each_tree_in(self, rope, &range, |language, tree| {
            let mut open = vec![tree.root_node()];
            while let Some(node) = open.pop() {
                if is_accepted(node, language) {
                    let (start, end) = (name(node).start_byte(), elements::range(node, &text).end);
                    let line = |at: usize| rope.byte_to_line(at.min(rope.len_bytes()));
                    if line(start) < line(end) && start <= range.end && range.start <= end {
                        found.push(Scope { start, end });
                    }
                }
                let mut cursor = node.walk();
                let mut is_child = cursor.goto_first_child_for_byte(range.start).is_some();
                while is_child && cursor.node().start_byte() <= range.end {
                    let child = cursor.node();
                    if child.start_position().row < child.end_position().row {
                        open.push(child);
                    }
                    is_child = cursor.goto_next_sibling();
                }
            }
        });
        found.sort_unstable_by_key(|scope| (scope.start, scope.end));
        found.dedup();
        found
    }
}

/// `BreadcrumbsProvider.acceptStickyElement`. Languages that `intellij-community` has none for go by Java's: members and lambdas.
fn is_accepted(node: Node, language: &str) -> bool {
    let kind = node.kind();
    if !node.is_named() {
        return false;
    }
    match language {
        "json" => kind == "pair" || node.parent().is_some_and(|parent| parent.kind() == "array"),
        // `STICKY_HELPERS`: no `if`, `for` or `try`.
        "python" => matches!(kind, "class_definition" | "function_definition" | "lambda" | "with_statement"),
        "yaml" => {
            matches!(kind, "block_mapping_pair" | "block_sequence_item" | "flow_pair")
                || kind.ends_with("_scalar") && kind != "string_scalar"
                || node.parent().is_some_and(|parent| parent.kind() == "flow_sequence")
        }
        "html" | "xml" => matches!(kind, "element" | "script_element" | "style_element"),
        "css" => kind == "rule_set" || kind.ends_with("_statement") || kind == "keyframe_block",
        "bash" | "toml" => false,
        _ => is_member(node, language) || is_lambda(node) || matches!(kind, "jsx_element" | "jsx_self_closing_element"),
    }
}

/// `JavaBreadcrumbsInfoProvider.acceptElement`: a member of a type or a file. What a function has is none, but for functions and types.
pub(crate) fn is_member(node: Node, language: &str) -> bool {
    let is_outside = |node: Node| {
        let parent = std::iter::successors(node.parent(), |node| node.parent()).find(|node| node.kind() != "export_statement");
        parent.is_some_and(|parent| is_root(parent) || has_declarations(parent, language) || parent.kind() == "field_declaration_list")
    };
    match declared_as(node, language) {
        Some(Declared::Field | Declared::FunctionValue) => is_outside(node),
        declared => declared.is_some(),
    }
}

/// `PsiLambdaExpression`, `PsiAnonymousClass`, and the like elsewhere.
pub(crate) fn is_lambda(node: Node) -> bool {
    let mut cursor = node.walk();
    matches!(
        node.kind(),
        "lambda"
            | "lambda_expression"
            | "arrow_function"
            | "closure_expression"
            | "func_literal"
            | "function_expression"
            | "generator_function"
            | "anonymous_function"
            | "anonymous_function_creation_expression"
            | "anonymous_method_expression"
            | "do_block"
    ) || node.kind() == "object_creation_expression" && node.children(&mut cursor).any(|child| child.kind() == "class_body")
}

/// Its name (`PsiNameIdentifierOwner.getTextOffset`), or itself.
pub(crate) fn name(node: Node) -> Node {
    if node.kind() == "object_creation_expression" {
        return node.child_by_field_name("type").unwrap_or(node);
    }
    if let Some(name) = node.child_by_field_name("name") {
        return name;
    }
    if let Some(declarator) = node.child_by_field_name("declarator") {
        return name_in(declarator);
    }
    if matches!(node.kind(), "const_element" | "property_element") {
        return node.named_child(0).unwrap_or(node);
    }
    let mut cursor = node.walk();
    // Not those in brackets of a group, such as Go's `const ( … )`.
    let names = |child: &Node| {
        let kind = child.kind();
        kind.ends_with("_declarator")
            || kind.ends_with("_spec")
            || matches!(kind, "variable_declaration" | "const_element" | "property_element")
    };
    let inner = node.named_children(&mut cursor).find(names);
    inner.filter(|inner| inner.prev_sibling().is_none_or(|before| before.kind() != "(")).map_or(node, name)
}

/// What a declarator of C declares.
fn name_in(declarator: Node) -> Node {
    let inner = declarator.child_by_field_name("name").or_else(|| declarator.child_by_field_name("declarator"));
    inner.map_or(declarator, name_in)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text of each scope's start and end: the rest of their lines, with the lines' numbers.
    fn scopes(language: &str, text: &str) -> Vec<(String, usize)> {
        let rope = Rope::from_str(text);
        let syntax = Syntax::new(crate::Language::named(language).unwrap());
        assert!(syntax.parse(&rope, None));
        let all = syntax.scopes(&rope, 0..rope.len_bytes());
        // Each line has those around it.
        for line in 0..rope.len_lines() {
            let at = rope.line_to_byte(line);
            let around: Vec<_> = all.iter().filter(|scope| scope.start <= at && at <= scope.end).copied().collect();
            assert_eq!(syntax.scopes(&rope, at..at), around, "{language}, line {line}");
        }
        let start = |scope: &Scope| text[scope.start..].lines().next().unwrap().to_owned();
        all.iter().map(|scope| (start(scope), rope.byte_to_line(scope.end))).collect()
    }

    fn check(language: &str, text: &str, expected: &[(&str, usize)]) {
        let expected: Vec<_> = expected.iter().map(|(start, line)| (start.to_string(), *line)).collect();
        assert_eq!(scopes(language, text), expected, "{language}");
    }

    #[test]
    fn members_and_lambdas() {
        let java = "@A\nclass B {\n  @C\n  int[] d = {\n    1\n  };\n  void e(\n    int f) {\n    if (f) {\n      int[] g = {\n      };\n    }\n    h(() -> {\n    });\n    new I() {\n    };\n  }\n  static {\n  }\n}\n";
        let expected = [("B {", 19), ("d = {", 5), ("e(", 16), ("() -> {", 13), ("I() {", 15), ("static {", 18)];
        check("java", java, &expected);
        let rust = "#[a]\nimpl B for C {\n    fn d() {\n        let e = [\n            1,\n        ];\n        f(|| {\n        });\n    }\n}\nconst G: H = [\n];\n";
        check("rust", rust, &[("impl B for C {", 9), ("d() {", 8), ("|| {", 7), ("G: H = [", 11)]);
        let go = "package a\n\ntype B struct {\n\tc int\n}\n\nconst (\n\td = 1\n)\n\nfunc (b B) e() {\n\tf := []int{\n\t}\n\tgo func() {\n\t}()\n}\n";
        check("go", go, &[("B struct {", 4), ("const (", 8), ("e() {", 15), ("func() {", 14)]);
        let cpp = "namespace a {\nint *b::c(\n    int d) {\n  int e[] = {\n  };\n}\n}\n";
        check("cpp", cpp, &[("a {", 6), ("c(", 5)]);
        let script = "export const a = {\n  b: 1,\n};\nclass C {\n  d() {\n    const e = {\n    };\n    const f = () => {\n    };\n  }\n}\ng(function () {\n});\n";
        check("javascript", script, &[("a = {", 2), ("C {", 10), ("d() {", 9), ("() => {", 8), ("function () {", 12)]);
    }

    #[test]
    fn the_languages_with_their_own() {
        let python = "@a\nclass B:\n    def c(self):\n        if d:\n            with e:\n                f()\n        g()\n\n\nh = 1\n";
        check("python", python, &[("B:", 6), ("c(self):", 6), ("with e:", 5)]);
        let json = "{\n  \"a\": {\n    \"b\": [\n      {\n        \"c\": 1\n      }\n    ]\n  }\n}\n";
        check("json", json, &[("\"a\": {", 7), ("\"b\": [", 6), ("{", 5)]);
        let yaml = "a:\n  b:\n    - c: 1\n      d: |\n        e\n        f\n\ng: 2\n";
        let found = scopes("yaml", yaml);
        assert_eq!(found[..4], [("a:".into(), 5), ("b:".into(), 5), ("- c: 1".into(), 5), ("d: |".into(), 5)]);
        let html = "<html>\n<body\n  a=\"b\">\n<script>\nfunction c() {\n}\n</script>\n</body>\n</html>\n";
        check("html", html, &[("<html>", 8), ("<body", 7), ("<script>", 6), ("c() {", 5)]);
        check("markdown", "# a\n\n```rust\nfn b() {\n}\n```\n", &[]);
        check("toml", "[a]\nb = 1\nc = [\n]\n", &[]);
    }
}
