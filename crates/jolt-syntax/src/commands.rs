// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community, for syntax trees of any language:
// - java/java-impl/src/com/intellij/codeInsight/completion/commands/JavaIntentionCommandOffsetProvider.java
// - java/java-impl/src/com/intellij/codeInsight/completion/commands/impl/JavaDeleteCompletionCommand.kt
// - java/java-impl/src/com/intellij/codeInsight/completion/commands/impl/JavaExtractConstantFieldParameterVariableMethodCompletionCommand.kt
// - java/java-impl/src/com/intellij/codeInsight/completion/commands/impl/JavaFormatCodeCompletionCommand.kt
// - java/java-impl/src/com/intellij/codeInsight/completion/commands/impl/JavaInlineMethodCompletionCommandProvider.kt
// - java/java-impl/src/com/intellij/codeInsight/completion/commands/impl/JavaParameterInfoCompletionCommand.kt
// - java/java-impl/src/com/intellij/codeInsight/completion/commands/impl/JavaRenameActionCommandProvider.kt
// - java/java-impl/src/com/intellij/codeInsight/completion/commands/impl/JavaSurroundWithCompletionCommandProvider.kt
// - platform/lang-impl/src/com/intellij/codeInsight/completion/command/commands/PsiElementCommentCompletionCommand.kt

//! What a command that is written after some code would be about.

use std::ops::Range;

use ropey::Rope;
use tree_sitter::Node;

use crate::Syntax;
use crate::elements::{ElementKind, brackets, has_statements, is_attached, is_call, joined, kind, near, range};
use crate::place::{has_declarations, is_class, is_function, is_name};
use crate::surrounding::{ancestors, field, is_listed};
use crate::typing::{Literal, is_interpolation, literal};
use crate::unwrapping::{is_bare, is_comment, is_root};

/// The most places that [`Subject::places`] has.
const MOST_PLACES: usize = 4;

/// What ends at a place, as ranges of bytes. White space before the place in its line is left out but for `whole` and `comment`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Subject {
    /// The largest element (`getHighLevelContext`).
    pub whole: Option<Range<usize>>,
    /// Whether that is a comment, and one that goes to the end of its line.
    pub comment: Option<bool>,
    /// Whether a comment is before it.
    pub follows_comment: bool,
    /// The declaration, block or statement around the place (`findTargetToRefactorInner`).
    pub around: Range<usize>,
    /// The largest statement or declaration, with its comments (`getTopWithTheSameOffset`).
    pub removable: Option<Range<usize>>,
    /// The name, and whether it is the one that a declaration gives.
    pub name: Option<Range<usize>>,
    pub is_declared: bool,
    /// Whether that is of a variable or a parameter of a function.
    pub is_local: bool,
    /// The name of the function that the call there is of.
    pub called: Option<Range<usize>>,
    /// The name of the function or type whose parameters or body end there.
    pub owner: Option<Range<usize>>,
    /// The largest expression.
    pub expression: Option<Range<usize>>,
    /// The loop, or the first `if`, of the block (`findControlFlowStatement`).
    pub flow: Option<Range<usize>>,
    /// Whether it is within a call's brackets.
    pub in_arguments: bool,
    /// Whether a statement ends there, but for its semicolon.
    pub ends_statement: bool,
    /// Whether nothing but statements or declarations can be there.
    pub in_list: bool,
    /// Whether it is within a string.
    pub in_string: bool,
    /// Where to look for what else can be done (`IntentionCommandOffsetProvider`): the place itself, and what its brackets are of.
    pub places: Vec<usize>,
}

fn is_flow(node: Node) -> bool {
    ["if_", "for_", "while_", "do_", "loop_", "foreach_", "enhanced_for_"].iter().any(|start| node.kind().starts_with(start))
        && ["statement", "expression"].iter().any(|end| node.kind().ends_with(end))
}

/// Whether what a name is given to is inside a function, and not the function or a member of a type.
fn is_local(name: Node) -> bool {
    let is_unnamed = |node: Node| {
        let kind = node.kind();
        kind.contains("lambda") || matches!(kind, "arrow_function" | "closure_expression" | "func_literal" | "function_expression")
    };
    let is_function = |node: Node| is_function(node) || is_unnamed(node);
    let around = ancestors(name).skip(1).find(|node| is_class(*node) || is_function(*node));
    around.is_some_and(|around| is_function(around) && declared_name(around) != Some(name))
}

/// The name that a declaration gives.
fn declared_name(node: Node) -> Option<Node> {
    let mut name = field(node, "name");
    let mut declarator = field(node, "declarator");
    while let Some(inner) = declarator {
        name = Some(inner);
        declarator = field(inner, "declarator");
    }
    name.filter(|name| is_name(*name))
}

/// Whether a name is what a declaration declares, not a use of it.
fn is_declaration(name: Node) -> bool {
    let Some(parent) = name.parent() else { return false };
    let is = |of: &str| field(parent, of) == Some(name);
    let kind = parent.kind();
    let is_part = ["scoped", "qualified", "member", "keyword_argument", "field_access", "attribute", "selector", "jsx"];
    is("declarator")
        || is("name") && !is_call(parent) && !is_part.iter().any(|part| kind.contains(part))
        || is("pattern") && (kind == "let_declaration" || kind.contains("parameter"))
        || is("left") && kind == "assignment"
        || is("parameter")
        || matches!(kind, "parameters" | "formal_parameters" | "method_parameters" | "block_parameters" | "typed_parameter")
            && is_name(name)
        || kind == "expression_list"
            && parent.parent().is_some_and(|around| field(around, "left") == Some(parent) && around.kind().contains("var_declaration"))
}

struct Reader<'a> {
    rope: &'a Rope,
    language: &'static str,
}

impl<'a> Reader<'a> {
    fn range(&self, node: Node) -> Range<usize> {
        range(node, &|byte| self.rope.get_byte(byte))
    }

    /// Whether a block ends with its last statement, not with a brace.
    fn is_indented(&self) -> bool {
        self.language == "python"
    }

    fn is_statement(&self, node: Node) -> bool {
        is_listed(node, self.language) || is_bare(node)
    }

    /// `PsiMember`.
    fn is_member(&self, node: Node) -> bool {
        node.is_named()
            && !is_comment(node)
            && !is_root(node)
            && (matches!(kind(node), ElementKind::Declaration | ElementKind::Field)
                || node.parent().is_some_and(|parent| has_declarations(parent, self.language)))
    }

    /// A declaration with its comments and attributes, which are in it in IntelliJ's trees, and with the sign after it.
    fn whole(&self, node: Node) -> Range<usize> {
        let text = |byte| self.rope.get_byte(byte);
        let is_own = |one: Node, sibling: Node| near(one, sibling, &text) && is_attached(sibling) && !self.is_beside(sibling);
        let first = if self.is_member(node) { joined(node, is_own, |_, _| false).0 } else { node };
        first.start_byte()..self.range(node).end
    }

    /// A comment after code in its line.
    fn is_beside(&self, node: Node) -> bool {
        let line = self.rope.line_to_byte(self.rope.byte_to_line(node.start_byte()));
        self.rope.byte_slice(line..node.start_byte()).chars().any(|char| !char.is_whitespace())
    }

    fn removable(&self, leaf: Node<'a>, end: usize) -> Option<Range<usize>> {
        let is_one = |node: &Node| self.is_statement(*node) || self.is_member(*node);
        // The sign after a declaration, as between the fields of a struct.
        let sign = matches!(leaf.kind(), "," | ";").then(|| leaf.prev_named_sibling()).flatten();
        if let Some(before) = sign.filter(is_one) {
            return Some(self.whole(before).start..end);
        }
        let first = ancestors(leaf).find(is_one).filter(|node| self.range(*node).end == end)?;
        if self.is_indented() {
            return Some(self.whole(first));
        }
        let same = ancestors(first).filter(is_one).take_while(|node| self.range(*node).end == end);
        same.last().map(|node| self.whole(node))
    }

    fn owner(&self, leaf: Node<'a>, end: usize) -> Option<Range<usize>> {
        let ends = |node: Option<Node>| node.is_some_and(|node| self.range(node).end == end);
        let node = ancestors(leaf).skip(1).find(|node| is_function(*node) || is_class(*node))?;
        let parameters = field(node, "parameters").or_else(|| field(field(node, "declarator")?, "parameters"));
        (ends(parameters) || brackets(field(node, "body")?).is_some() && ends(field(node, "body")))
            .then(|| declared_name(node))
            .flatten()
            .map(|name| name.byte_range())
    }

    fn flow(&self, leaf: Node<'a>) -> Option<Range<usize>> {
        let block = leaf.parent().filter(|block| matches!(leaf.kind(), "{" | "}") && has_statements(*block))?;
        let mut flow = ancestors(block).skip(1).find(|node| node.kind() != "else_clause").filter(|node| is_flow(*node))?;
        while flow.kind().starts_with("if_")
            && let Some(outer) = ancestors(flow).skip(1).find(|node| node.kind() != "else_clause").filter(|node| node.kind() == flow.kind())
        {
            flow = outer;
        }
        Some(flow.byte_range())
    }

    fn called(&self, root: Node<'a>, leaf: Node<'a>, end: usize) -> Option<Range<usize>> {
        let call = ancestors(leaf).skip(1).take_while(|node| node.end_byte() == end).find(|node| is_call(*node))?;
        let function = field(call, "name").or_else(|| field(call, "function"))?;
        let name = root.descendant_for_byte_range(function.end_byte().checked_sub(1)?, function.end_byte())?;
        is_name(name).then(|| name.byte_range())
    }

    fn places(&self, root: Node<'a>, at: usize, end: usize) -> Vec<usize> {
        let mut found = vec![end];
        if at != end {
            found.push(at);
        }
        let mut open = vec![end];
        while let Some(end) = open.pop().filter(|end| *end > 0) {
            let Some(leaf) = root.descendant_for_byte_range(end - 1, end) else { continue };
            if !matches!(leaf.kind(), ")" | "]" | "}") {
                continue;
            }
            let around = ancestors(leaf).skip(1).take_while(|node| node.end_byte() == end && !is_root(*node) && !is_class(*node));
            for start in around.map(|node| node.start_byte()) {
                if !found.contains(&start) && found.len() < MOST_PLACES {
                    found.push(start);
                    open.push(start);
                }
            }
        }
        found
    }
}

impl Syntax {
    /// What a command at a place would be about; none before it is read.
    pub fn subject(&self, rope: &Rope, at: usize) -> Option<Subject> {
        let root = self.tree()?.root_node();
        let reader = Reader { rope, language: self.language().name };
        let line = rope.line_to_byte(rope.byte_to_line(at));
        let blank = rope.byte_slice(line..at).chars_at(rope.byte_slice(line..at).len_chars()).reversed();
        let end = at - blank.take_while(|char| char.is_whitespace()).map(char::len_utf8).sum::<usize>();
        let mut subject = Subject { around: root.byte_range(), places: vec![at], ..Subject::default() };
        let here = root.descendant_for_byte_range(at, at).unwrap_or(root);
        let around = ancestors(here).find(|node| node.start_byte() < at && at < node.end_byte() || is_root(*node)).unwrap_or(root);
        subject.in_list = has_statements(around) || has_declarations(around, reader.language) || is_root(around);
        if end == line {
            // An empty line: only what is around it.
            subject.around = reader.range(around);
            return Some(subject);
        }
        let mut leaf = root.descendant_for_byte_range(end - 1, end)?;
        // The parts of a string or comment are in it.
        let whole = ancestors(leaf).take_while(|node| !is_interpolation(*node)).filter(|node| literal(*node).is_some()).last();
        subject.in_string = whole.is_some_and(|node| literal(node) == Some(Literal::String) && at < reader.range(node).end);
        leaf = whole.unwrap_or(leaf);
        let ends = |node: Node, end: usize| reader.range(node).end == end;
        if end == at && ends(leaf, end) {
            let is_within = |node: &Node| !reader.is_indented() || !node.child(0).is_some_and(|first| reader.is_statement(first));
            let whole =
                ancestors(leaf).take_while(|node| ends(*node, end) && !is_root(*node) && !node.is_error() && is_within(node)).last();
            if let Some(whole) = whole {
                subject.whole = Some(reader.range(whole));
                subject.comment = is_comment(whole).then(|| {
                    let text = rope.byte_slice(whole.byte_range()).to_string();
                    !text.starts_with("/*") && !text.starts_with("<!--")
                });
                subject.follows_comment = whole.prev_named_sibling().is_some_and(is_comment);
            }
        }
        let is_target = |node: &Node| {
            !is_root(*node) && (reader.is_member(*node) || has_statements(*node) || reader.is_statement(*node)) && !is_comment(*node)
        };
        if let Some(target) = ancestors(leaf).find(is_target) {
            let target = target.parent().filter(|parent| is_function(*parent)).unwrap_or(target);
            subject.around = reader.range(target);
        }
        if is_comment(leaf) {
            return Some(subject);
        }
        subject.name = (is_name(leaf) && leaf.end_byte() == end).then(|| leaf.byte_range());
        subject.is_declared = subject.name.is_some() && is_declaration(leaf);
        subject.is_local = subject.is_declared && is_local(leaf);
        subject.removable = reader.removable(leaf, end);
        subject.called = reader.called(root, leaf, end);
        subject.owner = reader.owner(leaf, end);
        subject.flow = reader.flow(leaf);
        subject.expression = self.expressions_before(rope, end).pop().map(|found| found.range);
        let mut calls = ancestors(here).filter(|node| node.kind().contains("argument"));
        subject.in_arguments = calls
            .any(|node| node.start_byte() < at && at < node.end_byte() && brackets(node).is_some() && node.parent().is_some_and(is_call));
        let after = rope.byte_slice(end..).chars().position(|char| !char.is_whitespace());
        let is_ended = after.is_some_and(|gap| rope.byte_slice(end..).get_char(gap) == Some(';'));
        subject.ends_statement = ancestors(leaf).find(|node| reader.is_statement(*node)).is_some_and(|node| {
            let last = reader.range(node).end;
            last == end || is_ended && last > end && last == end + after.unwrap_or(0) + 1
        });
        subject.places = reader.places(root, at, end);
        Some(subject)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Language;

    fn subject(name: &str, text: &str) -> (Subject, String) {
        let at = text.find('|').unwrap();
        let text = text.replacen('|', "", 1);
        let rope = Rope::from_str(&text);
        let syntax = Syntax::new(Language::for_path(std::path::Path::new(name)).unwrap());
        syntax.parse(&rope, None);
        (syntax.subject(&rope, at).unwrap(), text)
    }

    /// The largest element, what can be deleted, the name (`!` if declared), what owns it, the expression and the flow.
    fn found(name: &str, text: &str) -> [String; 6] {
        let (found, text) = subject(name, text);
        let cut = |range: Option<Range<usize>>| range.map_or(String::new(), |range| text[range].to_owned());
        let name = cut(found.name.clone()) + if found.is_declared { "!" } else { "" };
        [cut(found.whole), cut(found.removable), name, cut(found.owner), cut(found.expression), cut(found.flow)]
    }

    #[test]
    fn after_an_expression() {
        let found_in = |statement: &str| found("a.java", &format!("class A {{\n    void f() {{\n        {statement}\n    }}\n}}\n"));
        assert_eq!(found_in("g(1)|;"), ["g(1)", "", "", "", "g(1)", ""]);
        assert_eq!(found_in("g(1);|"), ["g(1);", "g(1);", "", "", "", ""]);
        assert_eq!(found_in("int a = b + c|;"), ["a = b + c", "", "c", "", "b + c", ""]);
        assert_eq!(found_in("int a| = b;")[2], "a!");
        assert!(subject("a.java", "class A { void f() { g(1|); } }").0.in_arguments);
        assert!(!subject("a.java", "class A { void f() { g(1)|; } }").0.in_arguments);
        assert!(subject("a.java", "class A { void f() { g(1)|; } }").0.ends_statement);
        assert!(!subject("a.java", "class A { void f() { g(1|, 2); } }").0.ends_statement);
    }

    #[test]
    fn calls_are_of_functions() {
        let called = |name: &str, text: &str| {
            let (found, text) = subject(name, text);
            found.called.map_or(String::new(), |range| text[range].to_owned())
        };
        assert_eq!(called("a.java", "class A { void f() { g(a.b(1)|); } }"), "b");
        assert_eq!(called("a.java", "class A { void f() { g(a.b(1))|; } }"), "g");
        assert_eq!(called("a.java", "class A { void f() { g(1);| } }"), "");
        assert_eq!(called("a.go", "package a\n\nfunc f() int { return b.c(1)| }\n"), "c");
        assert_eq!(called("a.rs", "fn f() { a.b(1)| }"), "b");
        assert_eq!(called("a.rs", "fn f() { a::b(1)|; }"), "b");
        assert_eq!(called("a.py", "a.b(1)|\n"), "b");
        assert_eq!(called("a.py", "a.b|(1)\n"), "");
    }

    #[test]
    fn names_inside_functions_are_local() {
        let is_local = |name: &str, text: &str| subject(name, text).0.is_local;
        assert!(is_local("a.java", "class A { void f(int a|) {} }") && is_local("a.java", "class A { void f() { int a| = 1; } }"));
        assert!(!is_local("a.java", "class A| {}") && !is_local("a.java", "class A { int a|; }"));
        assert!(!is_local("a.java", "class A { void f|() {} }") && !is_local("a.rs", "const A|: u8 = 1;"));
        assert!(is_local("a.rs", "fn f() { let a| = 1; }") && !is_local("a.rs", "struct A { a|: u8 }"));
        assert!(!is_local("a.py", "def f|(a):\n    pass\n"));
        assert!(is_local("a.py", "def f(a|, b: int):\n    pass\n") && is_local("a.py", "def f(a, b|: int):\n    pass\n"));
        assert!(!is_local("a.py", "def f(a, b: int|):\n    pass\n") && is_local("a.py", "def f(a, b=1, c|: int=2):\n    pass\n"));
        assert!(is_local("a.js", "function f(a|) {}\n") && is_local("a.ts", "const f = (a|: number) => a;\n"));
        assert!(is_local("a.go", "package a\n\nfunc f(a| int) {}\n") && is_local("a.rb", "def f(a|)\nend\n"));
    }

    #[test]
    fn after_a_closing_brace() {
        let flow = "if (a) {\n            b();\n        } else if (c) {\n            d();\n        }";
        let text = format!("class A {{\n    void f() {{\n        {flow}|\n    }}\n}}\n");
        assert_eq!(found("a.java", &text)[5], flow);
        assert_eq!(found("a.java", &text)[1], flow);
        let method = "/** It does. */\n    void f() {\n        b();\n    }";
        let after = found("a.java", &format!("class A {{\n    int c; // c\n    {method}|\n}}\n"));
        assert_eq!((after[1].as_str(), after[3].as_str()), (method, "f"));
        assert_eq!(found("a.java", "class A {\n    int b;\n}|\n")[3], "A");
        let after = found("a.rs", "/// It does.\n#[a]\nfn f() {\n    g();\n}|\n");
        assert_eq!((after[1].as_str(), after[3].as_str()), ("/// It does.\n#[a]\nfn f() {\n    g();\n}", "f"));
    }

    #[test]
    fn declarations_in_a_type() {
        assert_eq!(found("a.rs", "struct A {\n    b: u8,|\n    c: u8,\n}\n")[1], "b: u8,");
        assert_eq!(found("a.go", "package a\n\ntype A struct {\n\tB int|\n}\n")[1], "B int");
        assert_eq!(found("a.ts", "class A {\n    b = 1;|\n    c = 2;\n}\n")[1], "b = 1;");
        assert_eq!(found("a.py", "class A:\n    def f(self):\n        return 1|\n\n\nb = 2\n")[1], "return 1");
        assert_eq!(found("a.py", "class A:\n    def f(self):\n        return b|\n")[0], "return b");
    }

    #[test]
    fn comments_and_strings() {
        let (found, _) = subject("a.rs", "fn f() {\n    // a|\n    g();\n}\n");
        assert_eq!((found.comment, found.removable), (Some(true), None));
        assert_eq!(subject("a.c", "int a; /* b */|\n").0.comment, Some(false));
        assert!(subject("a.py", "a = \"b|c\"\n").0.in_string);
        assert!(!subject("a.py", "a = \"bc\"|\n").0.in_string);
        assert!(subject("a.py", "a = 1\n|\n").0.in_list);
        assert!(!subject("a.js", "f(\n|\n);\n").0.in_list);
    }

    #[test]
    fn where_to_look_for_actions() {
        let places = |name: &str, text: &str| {
            let (found, text) = subject(name, text);
            found.places.into_iter().map(|place| text[place..].chars().next().unwrap_or('$')).collect::<String>()
        };
        assert_eq!(places("a.rs", "fn f() {\n    if a {\n        b();\n    }|\n}\n"), "\n{i");
        assert_eq!(places("a.rs", "fn f() {\n    x(a)|;\n}\n"), ";(x");
        assert_eq!(places("a.rs", "fn f() {\n    xa|;\n}\n"), ";");
    }
}
