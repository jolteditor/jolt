// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community, for syntax trees of any language:
// - java/java-impl/src/com/intellij/codeInsight/template/postfix/util/JavaPostfixTemplatesUtils.java
// - java/java-impl/src/com/intellij/util/CommonJavaRefactoringUtil.java
// - java/java-analysis-impl/src/com/siyeh/ig/psiutils/BoolUtils.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/postfix/templates/PostfixTemplateExpressionSelectorBase.java
// - python/python-code-insight/src/com/jetbrains/python/codeInsight/postfix/PyPostfixUtils.java

//! The expressions that end at a place, which a postfix template can change.

use std::ops::Range;

use ropey::Rope;
use tree_sitter::Node;

use crate::Syntax;
use crate::elements::{child, is_call};
use crate::surrounding::{Finder, ancestors, field, is_listed, text};
use crate::typing::{Literal, literal};
use crate::unwrapping::{is_bare, is_comment, named};

/// An expression that ends at a place. Ranges are of bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub range: Range<usize>,
    /// The statement that is only this (`getTopmostExpression`).
    pub statement: Option<Range<usize>>,
    /// Where the statement starts that this is in, if something can go before that.
    pub before: Option<usize>,
    /// Its type as far as this file tells it, in the words of the language.
    pub sort: Option<String>,
    /// The opposite of it as a condition, if it isn't already said to be that.
    pub negated: Option<String>,
    /// Made of others without brackets.
    pub is_loose: bool,
    pub in_parentheses: bool,
    /// `isExtractable` is false for one.
    pub is_assignment: bool,
    /// A name that isn't a variable's, or a call of it: something to make a new one of.
    pub creates: Option<Creates>,
    /// Where another expression can take the place of it with a block in it (`isEnhancedSwitchAvailable`).
    pub is_whole_value: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Creates {
    Named,
    Called,
}

/// `ParenthesesUtils`' orders, as far as they matter here.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Order {
    Prefix,
    Binary,
    And,
    Or,
    Conditional,
    Any,
}

const COMPARISONS: [(&str, &str); 8] =
    [("==", "!="), ("!=", "=="), ("===", "!=="), ("!==", "==="), ("<", ">="), (">=", "<"), (">", "<="), ("<=", ">")];
/// Methods whose name tells what they give, whatever they are called on.
const TELLING: [(&str, &str); 3] = [
    (
        "boolean",
        "equals isEmpty contains startsWith endsWith hasNext containsKey containsValue isPresent matches equalsIgnoreCase hasOwnProperty \
         includes some every is_empty is_some is_none is_ok is_err starts_with ends_with contains_key isinstance callable any all startswith \
         endswith Contains StartsWith EndsWith Any All ContainsKey",
    ),
    ("int", "length size indexOf lastIndexOf hashCode compareTo len count intValue"),
    (
        "String",
        "toString trim substring toLowerCase toUpperCase concat replace strip ToString Trim Substring to_string str repr upper lower join",
    ),
];

fn is_one_of(name: &str, of: &str) -> bool {
    of.split_whitespace().any(|other| other == name)
}

impl<'a> Finder<'a> {
    fn text(&self, node: Node) -> String {
        text(node, self.rope)
    }

    fn sign(&self, node: Node) -> Option<String> {
        field(node, "operator").map(|sign| self.text(sign))
    }

    /// The word that a language has for whether something is so.
    fn condition(&self) -> &'static str {
        if self.language == "java" { "boolean" } else { "bool" }
    }

    /// The type of an expression as far as this file tells.
    fn sort_of(&self, node: Node<'a>, syntax: &Syntax) -> Option<String> {
        let kind = node.kind();
        let of = |node: Option<Node<'a>>| self.sort_of(node?, syntax);
        let condition = Some(self.condition().to_owned());
        if kind.contains("assignment") {
            return of(field(node, "left"));
        }
        match kind {
            "parenthesized_expression" => return of(node.named_child(0)),
            "ternary_expression" | "conditional_expression" => return of(field(node, "consequence")),
            "cast_expression" | "as_expression" | "type_cast_expression" | "satisfies_expression" => {
                let sort = field(node, "type").or_else(|| node.named_child(node.named_child_count().checked_sub(1)? as u32));
                return sort.map(|sort| self.text(sort));
            }
            "object_creation_expression" | "new_expression" | "composite_literal" | "struct_expression" => {
                let sort = field(node, "type").or_else(|| field(node, "constructor")).or_else(|| field(node, "name"));
                return sort.map(|sort| self.text(sort));
            }
            "array_creation_expression" => {
                let dimensions = named(node).iter().filter(|part| part.kind().contains("dimensions")).count().max(1);
                return field(node, "type").map(|sort| self.text(sort) + &"[]".repeat(dimensions));
            }
            "array" | "array_expression" | "array_initializer" => return Some("Array".into()),
            "list" | "list_comprehension" => return Some("list".into()),
            "set" | "set_comprehension" => return Some("set".into()),
            "dictionary" | "dictionary_comprehension" => return Some("dict".into()),
            "tuple" => return Some("tuple".into()),
            "update_expression" => return of(node.named_child(0)),
            "range_expression" => return Some("Range".into()),
            "generator_expression" => return Some("Generator".into()),
            "true"
            | "false"
            | "boolean"
            | "boolean_literal"
            | "instanceof_expression"
            | "comparison_operator"
            | "not_operator"
            | "boolean_operator"
            | "is_pattern_expression"
            | "is_expression" => return condition,
            "this" => return syntax.owners(self.rope, node.start_byte()).class.or(Some("Object".into())),
            "macro_invocation" => {
                let name = field(node, "macro").map(|name| self.text(name))?;
                let sort = [("vec", "Vec"), ("format", "String"), ("matches", "bool")].iter().find(|(other, _)| *other == name);
                return sort.map(|(_, sort)| (*sort).to_owned());
            }
            "char_literal" | "character_literal" | "rune_literal" => return Some("char".into()),
            _ => {}
        }
        if literal(node) == Some(Literal::String) {
            return Some("String".into());
        }
        if ["integer", "float", "number", "real_literal", "int_literal"].iter().any(|word| kind.contains(word)) {
            let text = self.text(node).to_lowercase();
            let is_hexadecimal = text.starts_with("0x");
            let is_real = kind.contains("float") || kind.contains("real") || text.contains('.');
            let sort = match text.chars().last() {
                Some('l') => "long",
                Some('f') if !is_hexadecimal => "float",
                _ if is_real => "double",
                _ => "int",
            };
            return Some(sort.to_owned());
        }
        if let Some(sign) = self.sign(node) {
            let signs = ["==", "!=", "<", ">", "<=", ">=", "&&", "||", "!", "===", "!==", "and", "or", "not", "in", "is", "instanceof"];
            if signs.contains(&sign.as_str()) {
                return condition;
            }
            let sides = [field(node, "left"), field(node, "right"), field(node, "operand"), field(node, "argument")];
            let sorts: Vec<_> = sides.into_iter().flatten().map(|side| of(Some(side))).collect();
            if sign == "+" && sorts.contains(&Some("String".into())) {
                return Some("String".into());
            }
            // The widest of them.
            let widest = ["double", "float", "long", "int"].iter().find(|wide| sorts.contains(&Some((**wide).to_owned())));
            return sorts
                .iter()
                .all(Option::is_some)
                .then(|| widest.map(|wide| (*wide).to_owned()).or_else(|| sorts.first().cloned().flatten()))
                .flatten();
        }
        if is_call(node) {
            let called = field(node, "name").or_else(|| field(node, "function"))?;
            let on = field(node, "object").is_some() || called.named_child_count() > 0;
            let name = self.leaf_name(called).filter(|_| !on).or_else(|| named(called).into_iter().last()).unwrap_or(called);
            let name = self.text(name);
            // What a collection has, by its type's last parameter.
            if on && matches!(name.as_str(), "get" | "getFirst" | "getLast" | "next" | "peek" | "poll" | "pop" | "orElse" | "getOrDefault")
            {
                let whole = of(field(node, "object").or_else(|| called.named_child(0)));
                let inner = whole.and_then(|sort| Some(sort[sort.find('<')? + 1..].strip_suffix('>')?.to_owned()));
                if let Some(inner) = inner.filter(|inner| self.language == "java" && !inner.is_empty()) {
                    let mut depth = 0;
                    let last = inner.char_indices().filter(|(_, c)| {
                        depth += i32::from(*c == '<') - i32::from(*c == '>');
                        depth == 0 && *c == ','
                    });
                    let start = last.last().map_or(0, |(at, _)| at + 1);
                    return Some(inner[start..].trim().to_owned());
                }
            }
            let known = if on { None } else { self.declared_type(node) };
            let made = ["list", "dict", "set", "tuple", "range", "sorted", "enumerate", "zip", "map", "filter", "reversed", "int", "float"];
            let made = made.iter().find(|made| self.language == "python" && !on && **made == name).map(|made| {
                if matches!(*made, "list" | "dict" | "set" | "tuple" | "int" | "float") { (*made).to_owned() } else { "list".to_owned() }
            });
            let telling = TELLING.iter().find(|(_, names)| is_one_of(&name, names)).map(|(sort, _)| *sort);
            let telling = telling.map(|sort| if sort == "boolean" { self.condition() } else { sort }.to_owned());
            return known.or(made).or(telling);
        }
        if matches!(kind, "array_access" | "subscript_expression" | "index_expression" | "subscript") {
            let base = of(field(node, "array").or_else(|| node.named_child(0)))?;
            return base.strip_suffix("[]").map(str::to_owned);
        }
        if let Some(name) = field(node, "field").or_else(|| field(node, "property")).or_else(|| field(node, "attribute")) {
            let name = self.text(name);
            if name == "length" || name == "Length" {
                return Some("int".into());
            }
            let is_own = node.named_child(0).is_some_and(|of| matches!(of.kind(), "this" | "self") || self.text(of) == "self");
            return is_own.then(|| self.sort_of_name(&name, node, syntax)).flatten();
        }
        if self.is_name(node) || kind == "variable_name" { self.sort_of_name(&self.text(node), node, syntax) } else { None }
    }

    /// The type that a variable is declared with, or that its first value tells.
    fn sort_of_name(&self, name: &str, at: Node, syntax: &Syntax) -> Option<String> {
        let name = name.trim_start_matches('$');
        let declared = syntax.declared(self.rope, at.start_byte());
        let variable = declared.iter().find(|variable| variable.name.trim_start_matches('$') == name)?;
        let sort = variable.sort.as_deref().map(str::trim).filter(|sort| !matches!(*sort, "var" | "auto" | "val" | "_" | "any"));
        if let Some(sort) = sort {
            return Some(sort.to_owned());
        }
        if variable.is_list {
            return Some("list".into());
        }
        let value = variable.value.as_deref()?.trim();
        let is_number =
            |text: &str| text.starts_with(|c: char| c.is_ascii_digit()) && text.chars().all(|c| c.is_alphanumeric() || c == '.');
        match value {
            "true" | "false" | "True" | "False" => Some(self.condition().to_owned()),
            _ if value.starts_with(['"', '\'', '`']) && value.len() > 1 && value.ends_with(&value[..1]) => Some("String".into()),
            _ if is_number(value) => Some(if value.contains('.') { "double" } else { "int" }.into()),
            _ => {
                let created = value.strip_prefix("new ")?;
                let sort = created[..created.find(['(', '{'])?].trim();
                (!sort.is_empty()).then(|| sort.to_owned())
            }
        }
    }

    fn order(&self, node: Node) -> Order {
        match self.sign(node).as_deref() {
            Some("&&" | "and") => Order::And,
            Some("||" | "or") => Order::Or,
            Some(_) if node.kind().contains("assignment") => Order::Any,
            Some(_) if field(node, "left").is_some() => Order::Binary,
            _ if matches!(node.kind(), "ternary_expression" | "conditional_expression") => Order::Conditional,
            _ if node.kind() == "instanceof_expression" || node.kind().contains("lambda") || node.kind() == "arrow_function" => {
                Order::Binary
            }
            _ => Order::Prefix,
        }
    }

    /// `ParenthesesUtils.getText`.
    fn in_order(&self, node: Node, order: Order) -> String {
        let text = self.text(node);
        if self.order(node) > order || self.order(node) == order && order != Order::Prefix { format!("({text})") } else { text }
    }

    /// `BoolUtils.getNegatedExpressionText`.
    fn negated(&self, node: Node<'a>, order: Order, syntax: &Syntax) -> String {
        let gap = |from: Node, to: Node| self.rope.byte_slice(from.end_byte()..to.start_byte()).to_string();
        if self.language == "python" {
            // `PyPostfixUtils.PY_PSI_INFO`.
            let text = self.text(node);
            return if self.order(node) == Order::Prefix && node.kind() != "comparison_operator" {
                format!("not {text}")
            } else {
                format!("not ({text})")
            };
        }
        if node.kind() == "parenthesized_expression"
            && let Some(inner) = node.named_child(0)
        {
            return format!("({})", self.negated(inner, Order::Any, syntax));
        }
        let opposite = match node.kind() {
            "true" => Some("false"),
            "false" => Some("true"),
            _ if matches!(node.kind(), "boolean_literal" | "boolean") => Some(if self.text(node) == "true" { "false" } else { "true" }),
            _ => None,
        };
        if let Some(opposite) = opposite {
            return opposite.to_owned();
        }
        if let (Some(condition), Some(first), Some(second), "ternary_expression" | "conditional_expression") =
            (field(node, "condition"), field(node, "consequence"), field(node, "alternative"), node.kind())
        {
            let text = [self.text(condition), self.negated(first, Order::Any, syntax), self.negated(second, Order::Any, syntax)];
            let text = format!("{}?{}:{}", text[0], text[1], text[2]);
            return if Order::Conditional >= order { format!("({text})") } else { text };
        }
        let sides = field(node, "left").zip(field(node, "right"));
        match (self.sign(node).as_deref(), sides) {
            (Some("!"), None) => {
                let mut operand = named(node).into_iter().rfind(|part| !is_comment(*part));
                // `getNegated` leaves out the parentheses.
                while let Some(inner) = operand.filter(|inner| inner.kind() == "parenthesized_expression") {
                    operand = inner.named_child(0);
                }
                if let Some(operand) = operand {
                    return if order == Order::Any { self.text(operand) } else { self.in_order(operand, order) };
                }
            }
            (Some(sign), Some((left, right))) => {
                let mark = field(node, "operator");
                let (before, after) = mark.map(|mark| (gap(left, mark), gap(mark, right))).unwrap_or_default();
                if let Some((_, other)) = COMPARISONS.iter().find(|(known, _)| *known == sign) {
                    let is_real = |side| matches!(self.sort_of(side, syntax).as_deref(), Some("double" | "float" | "f32" | "f64"));
                    // What isn't a number is neither less nor more than others.
                    if !sign.starts_with(['=', '!']) && (is_real(left) || is_real(right)) {
                        return format!("!({})", self.text(node));
                    }
                    return format!("{}{before}{other}{after}{}", self.text(left), self.text(right));
                }
                if sign == "&&" || sign == "||" {
                    let (other, own) = if sign == "&&" { ("||", Order::Or) } else { ("&&", Order::And) };
                    let text = format!("{}{before}{other}{after}{}", self.negated(left, own, syntax), self.negated(right, own, syntax));
                    return if own > order { format!("({text})") } else { text };
                }
            }
            _ => {}
        }
        if self.order(node) == Order::Prefix { format!("!{}", self.text(node)) } else { format!("!({})", self.text(node)) }
    }

    /// The statement among others that a node is in.
    fn statement_around(&self, node: Node<'a>) -> Option<Node<'a>> {
        // One that is the body of another has no place before it.
        let around = ancestors(node).find(|node| is_listed(*node, self.language) || is_bare(*node))?;
        (!is_bare(around)).then_some(around)
    }

    fn creates(&self, node: Node<'a>, syntax: &Syntax) -> Option<Creates> {
        let (name, creates) = if is_call(node) {
            (field(node, "name").or_else(|| field(node, "function"))?, Creates::Called)
        } else {
            (node, Creates::Named)
        };
        let text = self.text(name);
        let last = text.rsplit('.').next()?;
        let is_path = text.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '$'));
        let is_wanted = is_path && field(node, "object").is_none() && last.starts_with(char::is_uppercase);
        // A constant is all in capitals.
        let is_type = last.len() == 1 || last.chars().any(char::is_lowercase);
        let is_variable = || syntax.declared(self.rope, node.start_byte()).iter().any(|variable| variable.name == text);
        (is_wanted && is_type && !is_variable()).then_some(creates)
    }

    fn candidate(&self, node: Node<'a>, syntax: &Syntax) -> Option<Candidate> {
        let range = node.byte_range();
        let found = self.expression(range.clone())?;
        let parent = node.parent()?;
        let is = |name: &str| field(parent, name) == Some(node);
        let is_whole_value = is("value") && parent.kind().ends_with("declarator")
            || is("right") && parent.kind().starts_with("assignment")
            || parent.kind() == "return_statement"
            || parent.kind() == "argument_list";
        let is_negated = ancestors(parent).find(|node| node.kind() != "parenthesized_expression").is_some_and(|around| {
            self.sign(around).as_deref() == Some("!") && field(around, "left").is_none() || around.kind() == "not_operator"
        });
        // The body of another without braces is one too.
        let bare = (parent.kind() == "expression_statement" && is_bare(parent)).then(|| parent.byte_range());
        let statement = found.statement.or(bare);
        Some(Candidate {
            sort: self.sort_of(node, syntax),
            negated: (!is_negated).then(|| self.negated(node, Order::Any, syntax)),
            before: self.statement_around(node).map(|node| node.start_byte()),
            in_parentheses: node.kind() == "parenthesized_expression",
            is_assignment: node.kind().contains("assignment"),
            creates: self.creates(node, syntax),
            is_loose: found.is_loose,
            is_whole_value,
            statement,
            range,
        })
    }
}

impl Syntax {
    /// The statement that ends at a byte, with a semicolon after that or without, if it isn't one with a body.
    pub fn statement_before(&self, rope: &Rope, end: usize) -> Option<Range<usize>> {
        let tree = self.tree().filter(|_| end > 0)?;
        let language = self.language().name;
        let leaf = tree.root_node().descendant_for_byte_range(end - 1, end).filter(|leaf| literal(*leaf) != Some(Literal::Comment))?;
        let node = ancestors(leaf).find(|node| is_listed(*node, language) || is_bare(*node))?;
        let kind = node.kind();
        let is_plain =
            matches!(kind, "expression_statement" | "local_variable_declaration" | "lexical_declaration" | "variable_declaration")
                || kind == "local_declaration_statement"
                || language == "python";
        let has_semicolon = rope.get_byte(end) == Some(b';');
        let ends_there = node.end_byte() == end || node.end_byte() == end + 1 && has_semicolon;
        (is_plain && ends_there && !node.has_error()).then(|| node.byte_range())
    }

    /// The expressions that end at a byte, from the innermost.
    pub fn expressions_before(&self, rope: &Rope, end: usize) -> Vec<Candidate> {
        let Some(tree) = self.tree().filter(|_| end > 0) else { return Vec::new() };
        let finder = Finder { rope, root: tree.root_node(), language: self.language().name };
        let Some(leaf) = finder.root.descendant_for_byte_range(end - 1, end) else { return Vec::new() };
        if matches!(literal(leaf), Some(Literal::Comment)) {
            return Vec::new();
        }
        let is_whole = |node: &Node| node.end_byte() == end && !node.has_error() && finder.is_expression(*node);
        let mut found: Vec<Candidate> = Vec::new();
        for node in ancestors(leaf).take_while(|node| node.end_byte() <= end).filter(is_whole) {
            // The same text as a node in it.
            let candidate = finder.candidate(node, self);
            if let Some(candidate) = candidate.filter(|candidate| found.iter().all(|other| other.range != candidate.range)) {
                found.push(candidate);
            }
        }
        // A type isn't an expression by itself.
        let is_type = |node: Node| child(node, &["type_arguments"]).is_some() && !is_call(node);
        found.retain(|candidate| {
            finder.root.descendant_for_byte_range(candidate.range.start, candidate.range.end).is_none_or(|node| !is_type(node))
        });
        found
    }
}

#[cfg(test)]
mod tests {
    use crate::{Language, Syntax};
    use ropey::Rope;

    /// What ends at `|`: each with its type, `;` for a statement, and its opposite.
    fn found(name: &str, text: &str) -> Vec<String> {
        let rope = Rope::from_str(&text.replace('|', ""));
        let syntax = Syntax::new(Language::for_path(std::path::Path::new(name)).unwrap());
        syntax.parse(&rope, None);
        let found = syntax.expressions_before(&rope, text.find('|').unwrap());
        let show = |candidate: super::Candidate| {
            let text = rope.byte_slice(candidate.range).to_string();
            let sort = candidate.sort.unwrap_or("?".into());
            format!("{text}{}: {sort}", if candidate.statement.is_some() { ";" } else { "" })
        };
        found.into_iter().map(show).collect()
    }

    fn in_java(statement: &str) -> Vec<String> {
        found(
            "A.java",
            &format!("class A {{\n    int f;\n    void g(boolean a, int n, String[] xs, String s) {{\n        {statement}\n    }}\n}}\n"),
        )
    }

    #[test]
    fn expressions_with_their_types() {
        assert_eq!(in_java("a|;"), ["a;: boolean"]);
        assert_eq!(in_java("n + xs.length|;"), ["xs.length: int", "n + xs.length;: int"]);
        assert_eq!(in_java("int k = n * 2L|;"), ["2L: long", "n * 2L: long"]);
        assert_eq!(in_java("h(s.trim()|, 1);"), ["s.trim(): String"]);
        assert_eq!(in_java("xs[0]|;"), ["xs[0];: String"]);
        assert_eq!(in_java("new Foo<String>()|;"), ["new Foo<String>();: Foo<String>"]);
        assert_eq!(in_java("this.f|;"), ["this.f;: int"]);
        assert_eq!(in_java("(a && n > 1)|;"), ["(a && n > 1);: boolean"]);
        assert_eq!(in_java("// a|"), [""; 0]);
        assert_eq!(found("a.py", "def f(a: list[int]):\n    a|\n"), ["a;: list[int]"]);
        assert_eq!(found("a.py", "x = [1]\nlen(x)|\n"), ["len(x);: int"]);
        assert_eq!(found("a.ts", "const a = [1];\na|;\n"), ["a;: list"]);
        assert_eq!(found("a.go", "package a\n\nfunc f(a []int) {\n\ta|\n}\n"), ["a;: []int"]);
        assert_eq!(found("a.rs", "fn f(a: Option<u8>) {\n    a|\n}\n"), ["a;: Option<u8>"]);
    }

    fn negated(statement: &str) -> String {
        let text = format!("class A {{\n    void g(boolean a, boolean b, int n, double d) {{\n        {statement}¦;\n    }}\n}}\n");
        let rope = Rope::from_str(&text.replace('¦', ""));
        let syntax = Syntax::new(Language::for_path(std::path::Path::new("A.java")).unwrap());
        syntax.parse(&rope, None);
        syntax.expressions_before(&rope, text.find('¦').unwrap()).pop().unwrap().negated.unwrap()
    }

    #[test]
    fn opposites() {
        assert_eq!(negated("a"), "!a");
        assert_eq!(negated("!a"), "a");
        assert_eq!(negated("!(a && b)"), "a && b");
        assert_eq!(negated("n == 1"), "n != 1");
        assert_eq!(negated("d < 1"), "!(d < 1)");
        assert_eq!(negated("a && n > 1"), "!a || n <= 1");
        assert_eq!(negated("a || b && a"), "!a && (!b || !a)");
        assert_eq!(negated("(a || b)"), "(!a && !b)");
        assert_eq!(negated("a ? b : a"), "a?!b:!a");
        assert_eq!(negated("true"), "false");
        assert_eq!(negated("f(a)"), "!f(a)");
        assert_eq!(negated("n instanceof A"), "!(n instanceof A)");
    }
}
