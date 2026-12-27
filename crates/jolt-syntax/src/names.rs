// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from this file in intellij-community, for syntax trees of any language:
// - platform/lang-impl/src/com/intellij/openapi/editor/actions/NamedElementDuplicateHandler.java

//! The names that declarations give to things.

use std::ops::Range;

use ropey::Rope;
use tree_sitter::Node;

use crate::elements::{is_attached, is_comment};
use crate::separators::{declared, declared_as};
use crate::unwrapping::is_root;
use crate::{Syntax, for_each_tree_in, scopes};

/// Declarations besides those that `declared_as` knows, in alphabetical order.
const NAMED: [&str; 46] = [
    "annotation_type_declaration",
    "assignment",
    "assignment_expression",
    "catch_formal_parameter",
    "class_parameter",
    "const_parameter",
    "const_spec",
    "default_parameter",
    "enum_assignment",
    "enum_case",
    "enum_member_declaration",
    "enum_variant",
    "enumerator",
    "field_declaration",
    "formal_parameter",
    "init_declarator",
    "keyword_parameter",
    "labeled_statement",
    "let_declaration",
    "lifetime_parameter",
    "local_variable_declaration",
    "method_elem",
    "module_declaration",
    "optional_parameter",
    "optional_parameter_declaration",
    "optional_type_parameter_declaration",
    "parameter",
    "parameter_declaration",
    "preproc_def",
    "preproc_function_def",
    "property_promotion_parameter",
    "required_parameter",
    "resource",
    "short_var_declaration",
    "simple_parameter",
    "spread_parameter",
    "type_alias",
    "type_alias_statement",
    "type_parameter",
    "type_parameter_declaration",
    "type_spec",
    "typed_default_parameter",
    "typed_parameter",
    "var_spec",
    "variable_assignment",
    "variable_declarator",
];

impl Syntax {
    /// `findNameIdentifier`: the name of the largest declaration that the text of a range starts with, if it ends in the range too.
    pub fn declared_name(&self, rope: &Rope, range: Range<usize>) -> Option<Range<usize>> {
        let blanks = rope.bytes_at(range.start).take_while(|byte| matches!(byte, b'\n' | b'\t' | b' ')).count();
        let at = range.start + blanks;
        let mut found = None;
        if at >= range.end {
            return found;
        }
        for_each_tree_in(self, rope, &(at..at + 1), |language, tree| {
            let first = tree.root_node().descendant_for_byte_range(at, at + 1).map(|leaf| belongs_to(leaf, language));
            let is_within = |node: &Node| !is_root(*node) && range.start <= node.start_byte() && node.end_byte() <= range.end;
            let around = std::iter::successors(first, |node| node.parent()).take_while(is_within);
            found = found.take().or(around.filter_map(|node| name_of(node, language)).last().map(|name| name.byte_range()));
        });
        found
    }
}

/// What comments and attributes are a part of in IntelliJ's trees: comments only of what is in a type or a file.
fn belongs_to<'a>(node: Node<'a>, language: &str) -> Node<'a> {
    let Some(first) = std::iter::successors(Some(node), |node| node.parent()).find(|node| is_attached(*node)) else { return node };
    let (mut at, mut has_comment) = (first, false);
    while is_attached(at) {
        has_comment |= is_comment(at);
        let Some(next) = at.next_named_sibling() else { return node };
        at = next;
    }
    if has_comment && !scopes::is_member(declared(at), language) { node } else { at }
}

/// `PsiNameIdentifierOwner.getNameIdentifier`, if a node is one.
fn name_of<'a>(node: Node<'a>, language: &str) -> Option<Node<'a>> {
    // A property of CSS is a "declaration".
    if language == "css" {
        return None;
    }
    let node = declared(node);
    let parent = node.parent()?;
    let is_plain = matches!(
        parent.kind(),
        "parameters" | "lambda_parameters" | "formal_parameters" | "inferred_parameters" | "method_parameters" | "enum_body"
    ) || parent.kind() == "lambda_expression" && parent.child_by_field_name("parameters") == Some(node);
    if is_plain && is_simple(node) {
        return Some(node);
    }
    let is_named = match node.kind() {
        // Where a variable is declared by its first value.
        "assignment" | "assignment_expression" => matches!(language, "python" | "ruby" | "php"),
        kind => NAMED.binary_search(&kind).is_ok() || declared_as(node, language).is_some(),
    };
    let field = |name| node.child_by_field_name(name);
    let name = is_named.then(|| match scopes::name(node) {
        // Those that have it elsewhere.
        name if name == node => ["pattern", "left", "property", "label"].into_iter().find_map(field).or_else(|| {
            let has_no_field = matches!(node.kind(), "type_parameter" | "labeled_statement" | "typed_parameter" | "spread_parameter");
            let mut cursor = node.walk();
            let mut names = node.named_children(&mut cursor).filter(|child| is_simple(*child) || child.kind() == "variable_declarator");
            names.next().filter(|_| has_no_field)
        }),
        name => Some(name),
    });
    simple(name??)
}

/// The name in what it is written with, and none in a pattern with several.
fn simple(name: Node) -> Option<Node> {
    let field = |field| name.child_by_field_name(field);
    let last = || name.named_child(name.named_child_count().checked_sub(1)? as u32);
    let inner = match name.kind() {
        // `a.b = c`
        "attribute" => field("attribute"),
        "member_access_expression" | "scoped_property_access_expression" | "subscript" => field("name"),
        "call" => field("method").filter(|_| field("arguments").is_none()),
        // `a, b = c`
        "expression_list" | "pattern_list" | "left_assignment_list" => name.named_child(0),
        "variable_name" | "mut_pattern" | "ref_pattern" | "reference_pattern" if name.child_count() > 0 => last(),
        "variable_declarator" | "init_declarator" => Some(scopes::name(name)).filter(|inner| *inner != name),
        _ => return is_simple(name).then_some(name),
    };
    inner.and_then(simple)
}

fn is_simple(node: Node) -> bool {
    let kind = node.kind();
    let is_leaf = || node.child_count() == 0 && node.is_named();
    match kind {
        "word" | "constant" | "instance_variable" | "class_variable" | "global_variable" => true,
        "destructor_name" | "operator_name" | "lifetime" | "namespace_name" | "nested_namespace_specifier" | "qualified_name" => true,
        "private_property_identifier" | "scoped_identifier" | "string" | "operator" | "setter" => true,
        _ => is_leaf() && ["identifier", "name"].iter().any(|end| kind.ends_with(end)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_are_in_order() {
        assert!(NAMED.is_sorted());
    }

    /// What stands between two bars in some line of the text is the name that the line declares; the others declare none.
    fn check(language: &str, text: &str) {
        let rope = Rope::from_str(&text.replace('|', ""));
        let syntax = Syntax::new(crate::Language::named(language).unwrap());
        assert!(syntax.parse(&rope, None));
        for (line, marked) in text.lines().enumerate() {
            let start = rope.line_to_byte(line);
            let name = syntax.declared_name(&rope, start..rope.line_to_byte(line + 1));
            let mut shown = rope.line(line).to_string().trim_end_matches('\n').to_owned();
            if let Some(name) = name {
                shown.insert(name.end - start, '|');
                shown.insert(name.start - start, '|');
            }
            assert_eq!(shown, marked, "{language}");
        }
    }

    /// As the reference has it.
    #[test]
    fn java() {
        check(
            "java",
            "import a.b;\nclass |A| { int x; }\ninterface |I|<T> {}\nrecord |R|(int a, int b) {}\n@interface |N| {}\nenum |E| {}\n",
        );
        check(
            "java",
            "class A {\n  private static final int |A| = 1, B = 2;\n  @Override public int |f|(int a) { int b; return 1; }\n  void f() {\n    \
             int |a| = 1, b = 2;\n    var |x| = g(y -> 1);\n    a = 1;\n    for (int i = 0; i < 1; i++) {}\n    for (int i : x) {}\n    \
             g(y -> 1);\n    |label|: g();\n    new A() { int x; };\n    class |B| {}\n    try (var x = y) {}\n    int[] |a|, b[] = 1;\n    \
             if (a) { int x; }\n    { int x; }\n    return new A() { void g() {} };\n    /* c */ int a = 1;\n    g(1); int a;\n  }\n  \
             int |a|; int b;\n  /** doc */ void |f|() {}\n  /* c */ /* d */ int |x|;\n  // void f() {}\n  |A|() {}\n  { int x; }\n  \
             static { int x; }\n  @N(a = 1) int |x|;\n  int |a| = 1; // c\n  @Deprecated\n  int a =\n    1;\n}\n",
        );
        check(
            "java",
            "class A<\n  |T| extends B,\n  |U|> {}\nenum E {\n  |A|,\n  |B|(1) { int x; }\n}\n@interface N {\n  int |a|() default 1;\n}\n",
        );
        check(
            "java",
            "class A {\n  void f(\n    int |a|,\n    int |b|) {\n    try (\n      var |x| = y;\n      var |z| = y) {}\n    g(\n      \
             |x| -> 1,\n      (y) -> 2);\n    int a = 1,\n      |b| = 2;\n    for (\n      int |i| = 0;\n      i < 1;) {}\n  }\n}\n",
        );
        check("java", "module |a.b| {}\n");
    }

    /// As the reference has it.
    #[test]
    fn shell() {
        check(
            "bash",
            "|A|=1\n|f|() { echo a; }\nfunction |f|() { echo a; }\necho foo bar\nexport A=1\nfor i in a b; do echo $i; done\n|A|=1 echo a\n\
             |A|[0]=1\n|A|=1 B=2\n|f|() (echo a)\n{ A=1; }\nif [ a ]; then b=1; fi\n",
        );
    }

    /// As the reference has it.
    #[test]
    fn data_and_markup() {
        check("json", "{\n  \"a\": 1,\n  \"b\": {\"c\": 2}\n}\n");
        check("yaml", "a: 1\nb:\n  - c: {d: 2}\n");
        check("toml", "a = 1\nc = {b = 1}\n[d]\n");
        check("css", "a { color: red }\na {\n  color: red;\n}\n");
        check("html", "<div>\n  <p id=\"x\">text</p>\n  <script>let a = 1;</script>\n  <script>\n    let |a| = 1;\n  </script>\n</div>\n");
        check("markdown", "# Title\n\n- item\n");
    }

    #[test]
    fn rust() {
        check(
            "rust",
            "use a::b;\npub(crate) fn |f|(a: u8) -> u8 { a }\n#[a] pub struct |S|(u8);\nstruct T {\n    pub |a|: u8,\n    /// Doc.\n    |b|: u8,\n}\n\
             enum E {\n    |A|,\n    |B|(u8),\n}\nimpl A for B {}\nimpl A {\n    const |C|: u8 = 1;\n    type |D| = u8;\n    fn f(\n        \
             &self,\n        |a|: u8,\n    ) {\n        let |x| = 1;\n        let mut |y|: u8 = 2;\n        let (a, b) = c;\n        \
             let Some(z) = a else { return };\n        x = 2;\n        f(x, |a| a);\n        S {\n            a: 1,\n        };\n        \
             if x { let y = 1; }\n    }\n}\nmacro_rules! |m| { () => {} }\nmod |n| { }\nstatic |O|: u8 = 1;\ntrait |P| {}\n"
                .replace("f(x, |a| a)", "f(x, a)")
                .as_str(),
        );
    }

    #[test]
    fn python() {
        check(
            "python",
            "import a\nfrom a import b\n|x| = 1\n|y|: int = 1\nself.|z| = 2\n|a|, b = 1, 2\n(a, b) = c\nx += 1\na[0] = 1\ndef |f|(a): return 1\n\
             class |C|: pass\ndef g(\n    |a|,\n    |b|=1,\n    |c|: int = 2,\n    |d|: int,\n): pass\nf(\n    a=1,\n)\nfor i in a: pass\n",
        );
    }

    #[test]
    fn scripts() {
        check(
            "javascript",
            "import { a } from 'b';\nexport const |a| = 1;\nlet |b| = 1, c = 2;\nvar { d } = e;\nconst |f| = () => {};\nfunction |g|() {}\n\
             export default class |H| {}\nclass I {\n  |j| = 1;\n  #|k|() {}\n  static |l|() {}\n}\na = 1;\nconst m = {\n  n: 1,\n  |o|() {},\n};\n"
                .replace("#|k|", "|#k|")
                .as_str(),
        );
        check(
            "typescript",
            "interface |A| { a: 1 }\ntype |B| = string;\nenum C {\n  |D|,\n  |E| = 1,\n}\nclass F {\n  private |g|: string;\n  constructor(\n    \
             private |h|: string,\n    |i|?: number,\n  ) {}\n}\ndeclare const |j|: string;\nnamespace |K| {}\n",
        );
        check(
            "php",
            "<?php\n$|a| = 1;\nfunction |f|($a) {}\nclass B {\n  private $|c| = 1;\n  const |D| = 1;\n  public function |g|() {}\n}\n",
        );
        check("ruby", "|a| = 1\n|@b| = 2\ndef |c|; end\nclass |D|; end\nmodule |E|; end\nputs a\nself.|f| = 1\n");
    }

    #[test]
    fn compiled() {
        check(
            "go",
            "package a\n\nimport \"b\"\n\nvar |c| = 1\nconst |d| = 1\ntype |E| struct{}\n\nconst (\n\t|f| = 1\n)\n\ntype G struct {\n\t|h| int\n\tI\n}\n\n\
             func (g *G) |j|() {}\n\nfunc k(\n\t|l| int,\n) {\n\t|m| := 1\n\t|n|, o := 1, 2\n\tm = 2\n\tif p := 1; p > 0 {}\n}\n",
        );
        check(
            "cpp",
            "#include <a>\n#define |A| 1\n#define |B|(x) x\nint |c| = 1;\nint *|d|;\nstruct |E| { int a; };\ntypedef int |F|;\nvoid |g|(int a) {}\n\
             void H::|i|() {}\ntemplate <class T> class |J| {};\nusing |K| = int;\nnamespace |L| {}\nenum M {\n  |N|,\n  |O| = 1,\n};\nclass P {\n  \
             int |q|;\n  void |r|();\n  |~P|();\n};\nint s() {\n  t(1);\n  auto |u| = 1;\n  u = 2;\n  return 1;\n}\n",
        );
        check(
            "c_sharp",
            "using A;\nnamespace |B| {}\nclass |C| {}\nclass D {\n  private int |e| = 1;\n  public int |F| { get; set; }\n  void |G|(int a) {}\n  \
             void H(\n    int |i|,\n    int |j|) {\n    var |k| = 1;\n    k = 2;\n    L(1);\n  }\n}\nenum M {\n  |N|,\n  |O| = 1,\n}\n",
        );
    }
}
