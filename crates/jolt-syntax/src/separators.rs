// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community, for syntax trees of any language:
// - java/java-impl/src/com/intellij/codeInsight/daemon/impl/JavaLineMarkerProvider.java
// - java/java-syntax/src/com/intellij/java/syntax/element/WhiteSpaceAndCommentSetHolder.kt
// - python/python-code-insight/src/com/jetbrains/python/codeInsight/PyLineMarkerProvider.java
// - python/python-code-insight/src/com/jetbrains/python/codeInsight/PyLineSeparatorUtil.java
// - python/python-parser/src/com/jetbrains/python/parsing/LeadingCommentsBinder.java

//! The declarations with a line above them, to tell methods apart.

use std::ops::Range;

use ropey::Rope;
use tree_sitter::Node;

use crate::elements::{is_attached, near};
use crate::place::{has_declarations, is_class, is_function};
use crate::typing::{Literal, literal};
use crate::{Syntax, children_in};

/// How much room a declaration takes (`JavaLineMarkerProvider.getCategory`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Category {
    /// A field, or a method without a body or in one line. No line goes between these.
    Small,
    Large,
}

/// Declarations of one line, whatever their length.
const FIELDS: [&str; 26] = [
    "abstract_method_signature",
    "alias_declaration",
    "annotation_type_element_declaration",
    "associated_type",
    "const_declaration",
    "const_item",
    "constant_declaration",
    "declaration",
    "delegate_declaration",
    "enum_constant",
    "event_field_declaration",
    "field_declaration",
    "field_definition",
    "function_signature",
    "function_signature_item",
    "lexical_declaration",
    "method_signature",
    "property_declaration",
    "property_signature",
    "public_field_definition",
    "static_item",
    "type_alias_declaration",
    "type_definition",
    "type_item",
    "var_declaration",
    "variable_declaration",
];

/// Those with a body that aren't functions elsewhere.
const FUNCTIONS: [&str; 8] = [
    "conversion_operator_declaration",
    "destructor_declaration",
    "indexer_declaration",
    "macro_definition",
    "operator_declaration",
    "property_declaration",
    "static_initializer",
    "type_declaration",
];

impl Syntax {
    /// Where the declarations start that have a line above them, with their comments: bytes. For those from the lines of `range`.
    pub fn separators(&self, rope: &Rope, range: Range<usize>) -> Vec<usize> {
        let mut found = Vec::new();
        let Some(tree) = self.tree() else { return found };
        let from = rope.line_to_byte(rope.byte_to_line(range.start.min(rope.len_bytes())));
        let last = rope.byte_to_line(range.end.min(rope.len_bytes()));
        let to = rope.line_to_byte((last + 1).min(rope.len_lines())).max(from + 1);
        let text = Text { rope, language: self.language().name, range: from..to };
        text.collect(tree.root_node(), &mut found);
        found.retain(|start| (from..=to).contains(start));
        found.sort_unstable();
        found
    }
}

struct Text<'a> {
    rope: &'a Rope,
    language: &'static str,
    range: Range<usize>,
}

impl Text<'_> {
    fn byte(&self, at: usize) -> Option<u8> {
        self.rope.get_byte(at)
    }

    fn collect(&self, node: Node, found: &mut Vec<usize>) {
        let is_python = self.language == "python";
        let may_have = if is_python { matches!(node.kind(), "module" | "block") } else { self.is_container(node) };
        let nodes = if may_have { self.nearby(node) } else { children_in(node, &self.range) };
        let touches = |node: &Node| node.start_byte() <= self.range.end && self.range.start <= node.end_byte();
        if may_have && is_python {
            self.in_python(node, &nodes, found);
        } else if may_have {
            // What is above the view counts too.
            let first = nodes.iter().position(touches).unwrap_or(nodes.len());
            let mut before = (0..first).rev().find_map(|i| self.category(&nodes, i));
            for (i, node) in nodes.iter().enumerate().skip(first) {
                let Some(category) = self.category(&nodes, i) else {
                    if node.start_byte() > self.range.end && !is_bound(*node) {
                        break;
                    }
                    continue;
                };
                let start = self.start(&nodes, i);
                if start > self.range.end {
                    break;
                }
                if before.is_some_and(|before| (before, category) != (Category::Small, Category::Small)) {
                    found.push(start);
                }
                before = Some(category);
            }
        }
        // Only what goes over lines has declarations of its own.
        let has_lines = |node: &Node| node.start_position().row < node.end_position().row;
        for node in nodes.into_iter().filter(|node| touches(node) && has_lines(node)) {
            self.collect(node, found);
        }
    }

    /// A node's children in the range and just after it, and those before it up to the last declaration with its comments: a file
    /// can have any number of others.
    fn nearby<'b>(&self, node: Node<'b>) -> Vec<Node<'b>> {
        let mut nodes = Vec::new();
        let mut cursor = node.walk();
        if cursor.goto_first_child_for_byte(self.range.start).is_none() {
            return nodes;
        }
        let mut after = cursor.clone();
        let mut has_declaration = false;
        while cursor.goto_previous_sibling() {
            let node = cursor.node();
            if has_declaration && !is_bound(node) {
                break;
            }
            if node.is_named() {
                let from = nodes.len();
                push(node, &mut nodes);
                nodes[from..].reverse();
                has_declaration |= nodes[from..].iter().any(|node| self.is_declaration(*node));
            }
        }
        nodes.reverse();
        loop {
            let node = after.node();
            if node.is_named() {
                push(node, &mut nodes);
            }
            if node.start_byte() > self.range.end && !is_bound(node) || !after.goto_next_sibling() {
                return nodes;
            }
        }
    }

    fn is_declaration(&self, node: Node) -> bool {
        let declared = declared(node);
        if self.language == "python" { is_function(declared) || is_class(declared) } else { self.category_of(declared, || false).is_some() }
    }

    fn is_container(&self, node: Node) -> bool {
        // `PsiAnonymousClass`.
        let is_anonymous = node.parent().is_some_and(|parent| parent.kind() == "object_creation_expression");
        let is_module = |node: Node| matches!(node.kind(), "internal_module" | "module" | "class" | "singleton_class");
        !is_anonymous
            && (node.parent().is_none()
                || has_declarations(node, self.language)
                || matches!(node.kind(), "statement_block" | "body_statement") && node.parent().is_some_and(is_module))
    }

    fn category(&self, nodes: &[Node], index: usize) -> Option<Category> {
        let node = nodes[index];
        let has_lines = || self.rope.byte_slice(self.start(nodes, index)..node.end_byte()).chars().any(|c| c == '\n');
        self.category_of(declared(node), has_lines)
    }

    /// `has_lines` is whether the declaration goes over lines, with its comments.
    fn category_of(&self, node: Node, has_lines: impl Fn() -> bool) -> Option<Category> {
        let by_lines = || if has_lines() { Category::Large } else { Category::Small };
        Some(match declared_as(node, self.language)? {
            // Java has those of one line apart as well.
            Declared::Type if self.language == "java" => Category::Large,
            Declared::Type | Declared::FunctionValue => by_lines(),
            Declared::Function => {
                let has_body = node.child(node.child_count().saturating_sub(1) as u32).is_some_and(|last| last.kind() != ";");
                if has_body { by_lines() } else { Category::Small }
            }
            Declared::Field => Category::Small,
        })
    }

    /// Where a declaration starts in IntelliJ's trees: with the comments and attributes that belong to it
    /// (`PrecedingWhitespacesAndCommentsBinder`).
    fn start(&self, nodes: &[Node], index: usize) -> usize {
        let before = || nodes[..index].iter().rev().take_while(|node| is_bound(**node));
        if self.language == "java"
            && let Some(doc) = before().find(|comment| self.is_doc(**comment))
        {
            return doc.start_byte();
        }
        let mut first = nodes[index];
        for comment in before().filter(|comment| self.starts_line(**comment)) {
            if !near(*comment, first, &|at| self.byte(at)) {
                break;
            }
            first = *comment;
        }
        first.start_byte()
    }

    fn is_doc(&self, comment: Node) -> bool {
        let start = comment.start_byte();
        (start..start + 3).filter_map(|at| self.byte(at)).eq(*b"/**")
    }

    fn starts_line(&self, node: Node) -> bool {
        let start = node.start_byte();
        (0..start).rev().map_while(|at| self.byte(at)).take_while(|byte| *byte != b'\n').all(|byte| byte.is_ascii_whitespace())
    }

    /// `PyLineSeparatorUtil`: above a definition with another one before it in the same block.
    fn in_python(&self, node: Node, nodes: &[Node], found: &mut Vec<usize>) {
        fn owner(node: Node) -> Option<Node> {
            let is_definition = |node: &Node| matches!(node.kind(), "function_definition" | "class_definition");
            std::iter::successors(node.parent(), |node| node.parent()).find(is_definition)
        }
        // `isSeparatorAllowed`: what is at the top of the file, and the methods of its classes.
        let of_class = match Some(node).filter(|node| node.kind() == "block").and_then(owner) {
            None => false,
            Some(class) if class.kind() == "class_definition" && owner(class).is_none() => true,
            Some(_) => return,
        };
        let is_allowed = |node: Node| match declared(node).kind() {
            "function_definition" => true,
            "class_definition" => !of_class,
            _ => false,
        };
        for (i, node) in nodes.iter().enumerate().filter(|(_, node)| is_allowed(**node)).skip(1) {
            // `LeadingCommentsBinder`: all comments after the line of what is before.
            let is_comment = |node: &&Node| literal(**node) == Some(Literal::Comment);
            let comments = nodes[..i].iter().rev().take_while(is_comment).filter(|comment| self.starts_line(**comment));
            found.push(comments.last().unwrap_or(node).start_byte());
        }
    }
}

/// What a declaration is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Declared {
    /// Also a module, or an initializer of a class.
    Type,
    Function,
    /// `const f = () => { … }`.
    FunctionValue,
    Field,
}

/// What a node declares, if it is a declaration.
pub(crate) fn declared_as(node: Node, language: &str) -> Option<Declared> {
    let kind = node.kind();
    let is_block = kind == "block" && node.parent().is_some_and(|parent| parent.kind() == "class_body");
    let is_module = matches!(kind, "mod_item" | "module" | "internal_module" | "namespace_declaration" | "namespace_definition");
    if is_class(node) || is_block || is_module {
        Some(Declared::Type)
    } else if is_function(node) || FUNCTIONS.contains(&kind) && language != "php" {
        Some(Declared::Function)
    } else if is_function_value(node) {
        Some(Declared::FunctionValue)
    } else {
        FIELDS.contains(&kind).then_some(Declared::Field)
    }
}

/// The declaration in what is around it: `export`, a template's parameters, decorators.
pub(crate) fn declared(node: Node) -> Node {
    let inner = match node.kind() {
        "export_statement" => node.child_by_field_name("declaration").or_else(|| node.child_by_field_name("value")),
        "decorated_definition" => node.child_by_field_name("definition"),
        "ambient_declaration" | "template_declaration" | "expression_statement" => {
            node.named_child(node.named_child_count().saturating_sub(1) as u32)
        }
        _ => None,
    };
    inner.map_or(node, declared)
}

/// `const f = () => { … }`.
fn is_function_value(node: Node) -> bool {
    let mut cursor = node.walk();
    let is_function = |value: Node| matches!(value.kind(), "arrow_function" | "function_expression" | "generator_function");
    let value = |node: Node| node.child_by_field_name("value").is_some_and(is_function);
    let has_parts = matches!(node.kind(), "lexical_declaration" | "variable_declaration");
    value(node) || has_parts && node.named_children(&mut cursor).any(|child| child.kind() == "variable_declarator" && value(child))
}

/// A comment, or an attribute or a decorator beside its declaration.
fn is_bound(node: Node) -> bool {
    is_attached(node) || node.kind() == "decorator"
}

/// Adds a node, or those in it if it only groups them.
fn push<'a>(node: Node<'a>, nodes: &mut Vec<Node<'a>>) {
    if node.kind() == "enum_body_declarations" || node.kind().starts_with("preproc_if") {
        let mut cursor = node.walk();
        node.named_children(&mut cursor).for_each(|child| push(child, nodes));
    } else {
        nodes.push(node);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lines with `|` after them are those below a separator.
    fn check(language: &str, text: &str) {
        let expected: Vec<_> = text.lines().enumerate().filter(|(_, line)| line.ends_with('|')).map(|(line, _)| line).collect();
        let rope = Rope::from_str(&text.replace('|', ""));
        let syntax = Syntax::new(crate::Language::named(language).unwrap());
        assert!(syntax.parse(&rope, None));
        let lines = |range| -> Vec<_> { syntax.separators(&rope, range).into_iter().map(|start| rope.byte_to_line(start)).collect() };
        assert_eq!(lines(0..rope.len_bytes()), expected, "{language}");
        // The same from any part of it.
        for line in 0..rope.len_lines() {
            let start = rope.line_to_byte(line);
            let found = lines(start..start);
            assert!(expected.contains(&line) == found.contains(&line), "{language}, line {line}: {found:?}");
        }
    }

    #[test]
    fn java() {
        check(
            "java",
            "import a.B;

class A {
  int a;
  int b;

  void f() {|
  }

  int c;|
  abstract void g();
  void h() {}

  // On h.

  // On i,|
  // too.
  void i() {
  }

  /** Doc. */|

  // Between.
  int d = 1;

  static {|
  }

  @Override|
  public String toString() {
    return new Object() {
      int a;
      void f() {
      }
      void g() {
      }
    }.toString();
  }

  enum E { A, B;|
    int a;
    E() {|
    }
  }
}

record R() {}|
record S() {}|
",
        );
    }

    #[test]
    fn python() {
        check(
            "python",
            "import a

def f():
    def g():
        pass
    def h():
        pass

x = 1  # one

# On C.|

# Too.
@a
class C:
    x = 1

    def f(self):
        pass

    @a|
    def g(self):
        pass

    class D:
        def f(self):
            pass
        def g(self):
            pass

if x:
    def i():
        pass
    def j():|
        pass
",
        );
    }

    #[test]
    fn others() {
        check(
            "rust",
            "use a::B;

const A: u8 = 1;
const B: u8 = 2;

/// Doc.|
#[derive(Debug)]
pub struct S {
    a: u8,
    b: u8,
}

impl S {|
    fn a() {
    }

    // On b.|
    fn b() {
    }
}

trait T {|
    fn a();
    fn b();
    fn c() {|
    }
}
",
        );
        check(
            "go",
            "package a

import \"b\"

type S struct {
	a int
}

func (s S) f() {|
}

const a = 1|
var b = 2

func g() {|
}
",
        );
        check(
            "typescript",
            "import a from \"a\";

const a = 1;
const b = () => {|
  function c() {
  }
  function d() {
  }
};

export class C {|
  a = 1;
  b: string;

  constructor() {|
  }

  @a()|
  get c() {
    return { f() {
    }, g() {
    } };
  }
}
",
        );
        check(
            "cpp",
            "#ifndef A
#define A
struct A;
struct B {|
  int a;
  void f();
  void g() {|
  }
};

namespace n {|
void f() {
}

template <class T>|
void g() {
}
}
#endif
",
        );
    }
}
