// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community, for syntax trees of any language:
// - java/java-frontback-impl/src/com/intellij/codeInsight/CodeInsightFrontbackUtil.java
// - java/java-impl/src/com/intellij/codeInsight/generation/surroundWith/JavaExpressionSurroundDescriptor.java
// - java/java-impl/src/com/intellij/codeInsight/generation/surroundWith/JavaStatementsSurroundDescriptor.java
// - java/java-impl/src/com/intellij/codeInsight/generation/surroundWith/JavaSurroundWithStatementRangeAdjuster.java
// - java/java-impl/src/com/intellij/codeInsight/generation/surroundWith/SurroundWithUtil.java, and the surrounders beside it
// - json/backend/src/com/intellij/json/surroundWith/JsonSurroundDescriptor.java
// - platform/lang-impl/src/com/intellij/lang/folding/CustomFoldingSurroundDescriptor.java
// - python/python-psi-impl/src/com/jetbrains/python/refactoring/PyRefactoringUtil.java

//! What is in a range of the text that Surround With can put something around.

use std::ops::Range;

use ropey::Rope;
use tree_sitter::Node;

use crate::Syntax;
use crate::elements::{brackets, child, has_statements, is_call};
use crate::typing::{Literal, literal};
use crate::unwrapping::{after_label, is_bare, is_comment, is_group, is_root, named, statement, trimmed_range};

/// Ranges are of bytes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Surroundable {
    pub statements: Option<Statements>,
    pub expression: Option<Expression>,
    /// Whole lines that comments can go around.
    pub lines: Option<Range<usize>>,
    pub values: Option<Values>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statements {
    pub range: Range<usize>,
    /// Where each of them starts, and the comments with them.
    pub starts: Vec<usize>,
    pub place: Place,
    /// Declarations of what is still used after the statements.
    pub declared: Vec<Declared>,
    /// The expression, if they are only one, in a function.
    pub returnable: Option<Range<usize>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// Among others.
    List,
    /// What another statement does, without braces.
    Only,
    /// What a case after an arrow does: only one statement can be there. Those in it, if it is in braces, and the expression
    /// that is the case's value.
    Arm { inner: Option<Range<usize>>, value: Option<Range<usize>> },
}

/// A declaration that goes before what surrounds it, with what is left of it there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declared {
    pub range: Range<usize>,
    /// The declaration by itself: with a value of its type's in place of each value, and with none.
    pub initialized: String,
    pub bare: String,
    pub assignments: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expression {
    pub range: Range<usize>,
    /// The statement that is only this.
    pub statement: Option<Range<usize>>,
    /// The statement of an expression that this is a part of.
    pub around: Option<Range<usize>>,
    pub sort: Sort,
    /// Made of others without brackets.
    pub is_loose: bool,
}

/// What is known of an expression's type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    Boolean,
    /// Neither true or false, nor nothing.
    Plain,
    /// Something that can be missing.
    Object,
    Nothing,
    Unknown,
}

/// Values or properties of JSON.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Values {
    pub range: Range<usize>,
    /// Where each of them starts.
    pub starts: Vec<usize>,
    pub are_properties: bool,
}

/// Ends of the names of nodes that aren't expressions.
const NO_EXPRESSIONS: [&str; 34] = [
    "statement",
    "declaration",
    "definition",
    "_item",
    "type",
    "type_identifier",
    "pattern",
    "parameter",
    "parameters",
    "argument_list",
    "arguments",
    "argument",
    "clause",
    "block",
    "body",
    "declarator",
    "modifiers",
    "modifier",
    "comment",
    "label",
    "content",
    "fragment",
    "sequence",
    "source_file",
    "program",
    "module",
    "translation_unit",
    "compilation_unit",
    "list_splat",
    "pair",
    "arm",
    "group",
    "specifier",
    "ERROR",
];
/// The fields of nodes where a name is no expression.
const NAMES: [&str; 14] = [
    "name",
    "property",
    "field",
    "attribute",
    "type",
    "pattern",
    "declarator",
    "parameters",
    "parameter",
    "key",
    "label",
    "alias",
    "left",
    "function",
];

pub(crate) fn text(node: Node, rope: &Rope) -> String {
    rope.byte_slice(node.byte_range()).to_string()
}

pub(crate) fn field<'a>(node: Node<'a>, name: &str) -> Option<Node<'a>> {
    node.child_by_field_name(name)
}

pub(crate) fn ancestors(node: Node) -> impl Iterator<Item = Node> {
    std::iter::successors(Some(node), |node| node.parent())
}

/// Whether there is a line break between two nodes, or at the end of the first.
fn is_broken(before: Node, after: Node, rope: &Rope) -> bool {
    // Bytes: the last one may be a part of a character.
    let from = before.end_byte().saturating_sub(1);
    rope.bytes_at(from).take(after.start_byte().saturating_sub(from)).any(|byte| byte == b'\n')
}

/// The statements and comments of a list of them.
fn listed<'a>(list: Node<'a>, language: &str) -> Option<Vec<Node<'a>>> {
    let mut found = if is_group(list) {
        after_label(list)
    } else if list.kind() == "switch_block" || list.kind() == "match_block" {
        return None;
    } else if has_statements(list) {
        named(list)
    } else if is_root(list) && matches!(language, "python" | "javascript" | "typescript" | "tsx" | "php" | "c_sharp") {
        named(list)
            .into_iter()
            .map(|node| if node.kind() == "global_statement" { node.named_child(0).unwrap_or(node) } else { node })
            .collect()
    } else if language == "python" && field(list, "body").is_some() {
        // The comments before a block's first statement are beside it.
        let body = field(list, "body")?;
        named(list).into_iter().filter(|node| is_comment(*node) || *node == body).collect()
    } else {
        return None;
    };
    let is_list = |node: &Node| node.kind() == "statement_list" || node.kind() == "block" && brackets(*node).is_none();
    if let Some(at) = found.iter().position(is_list) {
        let inside = named(found[at]);
        found.splice(at..=at, inside);
    }
    Some(found)
}

/// Whether a node is one of a list of statements.
pub(crate) fn is_listed(node: Node, language: &str) -> bool {
    !is_comment(node) && node.parent().and_then(|parent| listed(parent, language)).is_some_and(|list| list.contains(&node))
}

fn is_statement(node: Node, language: &str) -> bool {
    let kind = node.kind();
    if language == "python" && matches!(kind, "function_definition" | "class_definition" | "decorated_definition") {
        return false;
    }
    !(kind.contains("label") && kind != "labeled_statement"
        || kind.contains("import") && kind != "import_expression"
        || kind == "export_statement")
        && kind != "php_tag"
}

/// Whether a node is what a case after an arrow does.
fn is_arm(node: Node) -> bool {
    let Some(parent) = node.parent() else { return false };
    parent.kind() == "switch_rule" && !node.kind().contains("label") && !is_comment(node)
        || parent.kind() == "match_arm" && field(parent, "value") == Some(node)
}

pub(crate) struct Finder<'a> {
    pub rope: &'a Rope,
    pub root: Node<'a>,
    pub language: &'static str,
}

impl<'a> Finder<'a> {
    fn leaf(&self, at: usize) -> Option<Node<'a>> {
        self.root.descendant_for_byte_range(at, (at + 1).min(self.rope.len_bytes()))
    }

    /// `findStatementsInRange`.
    fn statements(&self, range: Range<usize>) -> Option<(Vec<Node<'a>>, Place)> {
        let node = self.root.descendant_for_byte_range(range.start, range.end)?;
        // A comment that ends with its line.
        let ends = |node: &Node| node.end_byte() == range.end || is_comment(*node) && node.end_byte() == range.end + 1;
        for around in ancestors(node) {
            if let Some(list) = listed(around, self.language) {
                let first = list.iter().position(|node| node.start_byte() == range.start);
                let last = list.iter().rposition(ends);
                if let (Some(first), Some(last)) = (first, last)
                    && first <= last
                {
                    let found = list[first..=last].to_vec();
                    return found.iter().all(|node| is_statement(*node, self.language)).then_some((found, Place::List));
                }
            }
            let inside: Vec<_> =
                named(around).into_iter().filter(|node| range.start <= node.start_byte() && node.end_byte() <= range.end).collect();
            if let Some((last, comments)) = inside.split_last()
                && comments.iter().all(|node| is_comment(*node))
                && inside[0].start_byte() == range.start
                && ends(last)
            {
                if is_arm(*last) {
                    let inner = brackets(*last).filter(|(open, _)| open.kind() == "{" && matches!(last.kind(), "block"));
                    let inner = inner.map(|(open, close)| trimmed_range(open.end_byte()..close.start_byte(), self.rope));
                    let switch = ancestors(*last).find(|node| node.kind() == "switch_expression");
                    let is_value = switch
                        .and_then(|node| node.parent())
                        .is_some_and(|parent| parent.kind() != "expression_statement" && !has_statements(parent));
                    let value = (last.kind() == "expression_statement" && is_value).then(|| last.named_child(0)).flatten();
                    return Some((inside, Place::Arm { inner, value: value.map(|value| value.byte_range()) }));
                }
                if is_bare(*last) {
                    return Some((inside, Place::Only));
                }
            }
            if around.start_byte() < range.start && range.end < around.end_byte() {
                break;
            }
        }
        None
    }

    pub fn is_name(&self, node: Node) -> bool {
        node.child_count() == 0 && (node.kind().ends_with("identifier") || node.kind() == "name")
    }

    /// `needToDeclareOut`: whether a name is used after the statements where they are.
    fn is_used(&self, name: &str, after: Node, list: Node) -> bool {
        let mut open = vec![list];
        while let Some(node) = open.pop() {
            if node.end_byte() <= after.end_byte() {
                continue;
            }
            if node.start_byte() >= after.end_byte() && self.is_name(node) && self.rope.byte_slice(node.byte_range()) == name {
                return true;
            }
            open.extend(named(node));
        }
        false
    }

    /// `moveDeclarationsOut` for one statement.
    fn declared(&self, node: Node<'a>, last: Node<'a>) -> Option<Declared> {
        let list = last.parent()?;
        let list = if list.kind() == "statement_list" { list.parent().unwrap_or(list) } else { list };
        let is_rust = self.language == "rust";
        let is_script = matches!(self.language, "javascript" | "typescript" | "tsx");
        let declaration = child(node, &["variable_declaration"]).filter(|_| node.kind() == "local_declaration_statement").unwrap_or(node);
        let kind = declaration.kind();
        if !(matches!(
            kind,
            "local_variable_declaration" | "declaration" | "let_declaration" | "lexical_declaration" | "variable_declaration"
        )) {
            return None;
        }
        // Each name, with its value and what the declaration says instead of it.
        let mut parts = Vec::new();
        if is_rust {
            let pattern = field(node, "pattern").filter(|pattern| pattern.kind() == "identifier")?;
            parts.push((pattern, field(node, "value")));
        } else {
            let mut cursor = declaration.walk();
            for part in declaration.children(&mut cursor).filter(|node| node.is_named()) {
                let declarator = field(part, "declarator").unwrap_or(part);
                if part.kind().ends_with("declarator") {
                    let name = ancestors(self.leaf_name(field(part, "name").unwrap_or(declarator))?).next()?;
                    let last = part.named_child(part.named_child_count().checked_sub(1)? as u32);
                    let is_named = is_script && field(part, "name").is_some_and(|name| name.kind() != "identifier");
                    if is_named {
                        return None;
                    }
                    let after_sign = last.filter(|last| last.prev_sibling().is_some_and(|sign| sign.kind() == "="));
                    parts.push((name, field(part, "value").or(after_sign)));
                } else if self.language != "java" && part.kind() == "identifier" && field(declaration, "type") != Some(part) {
                    parts.push((part, None));
                }
            }
        }
        if !parts.iter().any(|(name, _)| self.is_used(&text(*name, self.rope), last, list)) {
            return None;
        }
        let type_name = field(declaration, "type").map(|node| text(node, self.rope));
        if !is_rust && !is_script && matches!(type_name.as_deref(), None | Some("var" | "auto" | "auto&" | "__auto_type")) {
            return None;
        }
        let type_name = type_name.unwrap_or_default();
        let default = match type_name.as_str() {
            "boolean" | "bool" => "false",
            "byte" | "short" | "int" | "long" | "float" | "double" | "char" | "size_t" | "unsigned" | "decimal" | "uint" | "ulong" => "0",
            _ if self.language == "c" => "0",
            _ if self.language == "cpp" => "{}",
            _ => "null",
        };
        let whole = text(node, self.rope);
        let mut initialized = whole.clone();
        let mut bare = whole;
        let mut assignments = Vec::new();
        for (name, value) in parts.iter().rev() {
            let Some(value) = value else { continue };
            let text = |node: Node| text(node, self.rope);
            let mut written = text(*value);
            if value.kind() == "array_initializer" {
                let sizes = field(name.parent()?, "dimensions").map(text).unwrap_or_default();
                written = format!("new {type_name}{sizes}{written}");
            } else if value.kind() == "initializer_list" {
                if self.language == "c" {
                    return None;
                }
                written = format!("{type_name}{written}");
            }
            assignments.insert(0, format!("{} = {written};", text(*name)));
            let at = value.start_byte() - node.start_byte()..value.end_byte() - node.start_byte();
            let before = bare[..at.start].trim_end().trim_end_matches('=').trim_end().len();
            bare.replace_range(before..at.end, "");
            let is_pointer = name.parent().is_some_and(|parent| parent.kind() == "pointer_declarator");
            let default = match self.language {
                "c" if is_pointer => "NULL",
                "cpp" if is_pointer => "nullptr",
                _ => default,
            };
            if is_rust || is_script {
                initialized.clone_from(&bare);
            } else {
                initialized.replace_range(at, default);
            }
        }
        if let Some(rest) = bare.strip_prefix("const ").filter(|_| is_script) {
            bare = format!("let {rest}");
            initialized.clone_from(&bare);
        }
        if self.language == "java" && !assignments.is_empty() {
            // One that is final has no other value.
            if let Some(modifiers) = child(node, &["modifiers"]).filter(|modifiers| child(*modifiers, &["final"]).is_some()) {
                let gap = field(node, "type")?.start_byte() - node.start_byte();
                let rest = text(modifiers, self.rope).replace("final", "");
                let rest = rest.split_whitespace().map(|word| format!("{word} ")).collect::<String>();
                bare.replace_range(..gap, &rest);
                initialized.clone_from(&bare);
            }
        }
        Some(Declared { range: node.byte_range(), initialized, bare, assignments })
    }

    /// The name in a declarator.
    pub fn leaf_name(&self, node: Node<'a>) -> Option<Node<'a>> {
        if self.is_name(node) {
            return Some(node);
        }
        named(node).into_iter().find_map(|node| self.leaf_name(node))
    }

    pub fn is_expression(&self, node: Node) -> bool {
        let kind = node.kind();
        if !node.is_named() && !matches!(kind, "this" | "self" | "true" | "false" | "null" | "nil" | "none") || is_root(node) {
            return false;
        }
        if NO_EXPRESSIONS.iter().any(|end| kind.ends_with(end)) && kind != "conditional_type" {
            return false;
        }
        let Some(parent) = node.parent() else { return false };
        // A name of something, not its value.
        let is_named = NAMES.iter().any(|name| field(parent, name) == Some(node));
        let parent_names =
            ["parameters", "parameter", "pattern", "modifiers", "attribute", "import", "package", "use_", "scoped", "dotted_name", "label"];
        let is_value = field(parent, "value") == Some(node) || field(parent, "left") == Some(node) && parent.kind().contains("binary");
        is_value
            || !is_named && literal(parent) != Some(Literal::String) && !parent_names.iter().any(|name| parent.kind().contains(name))
            || parent.kind() == "binary_expression"
            || self.language == "python" && parent.kind().ends_with("operator")
    }

    /// `findExpressionInRange`, and part of a row of operands (`getSelectedExpression`).
    pub fn expression(&self, range: Range<usize>) -> Option<Expression> {
        let node = self.root.descendant_for_byte_range(range.start, range.end)?;
        let whole = ancestors(node).take_while(|node| node.byte_range() == range).filter(|node| self.is_expression(*node)).last();
        let Some(node) = whole else {
            // `b + c` of `a + b + c`.
            let sign = field(node, "operator").filter(|_| node.end_byte() == range.end)?;
            let same = |other: &Node| field(*other, "operator").is_some_and(|other| other.kind() == sign.kind());
            let left = std::iter::successors(field(node, "left"), |node| field(*node, "left")).take_while(same);
            left.filter_map(|node| field(node, "right")).find(|right| right.start_byte() == range.start)?;
            let sort = self.sort(node);
            return Some(Expression { range, statement: None, around: None, sort, is_loose: true });
        };
        let mut only = node;
        // Without its semicolon it isn't a statement yet.
        let is_only_it = |parent: &Node| parent.kind() == "expression_statement" || parent.is_error() && parent.byte_range() == range;
        while let Some(parent) = only.parent().filter(is_only_it) {
            only = parent;
        }
        let is_last = only == node && self.language == "rust" && !is_arm(node) && !is_bare(node);
        let is_only = only != node || is_last || node.parent().is_some_and(|parent| listed(parent, self.language).is_some());
        let is_else =
            ancestors(only).nth(1).is_some_and(|parent| parent.kind() == "else_clause" || field(parent, "alternative") == Some(only));
        let own = statement(only).filter(|_| is_only && (is_else || !is_bare(only))).map(|node| node.byte_range());
        let around = ancestors(node).skip(1).find(|node| node.kind() == "expression_statement").filter(|_| own.is_none());
        let around = around.filter(|around| around.parent().is_some_and(|parent| listed(parent, self.language).is_some()));
        let kind = node.kind();
        let is_loose = ["binary", "assignment", "ternary", "conditional", "lambda", "arrow_function", "operator"]
            .iter()
            .any(|name| kind.contains(name));
        Some(Expression { range, statement: own, around: around.map(|node| node.byte_range()), sort: self.sort(node), is_loose })
    }

    /// What the tree knows of an expression's type.
    fn sort(&self, node: Node<'a>) -> Sort {
        let kind = node.kind();
        if let Some(sign) = field(node, "operator") {
            if kind.contains("assignment") {
                return Sort::Unknown;
            }
            let signs = ["==", "!=", "<", ">", "<=", ">=", "&&", "||", "!", "===", "!==", "and", "or", "not", "in", "is", "instanceof"];
            // A name can say what a sign means only in some languages.
            return if signs.contains(&text(sign, self.rope).as_str()) { Sort::Boolean } else { Sort::Plain };
        }
        match kind {
            "parenthesized_expression" => node.named_child(0).map_or(Sort::Unknown, |inner| self.sort(inner)),
            "true"
            | "false"
            | "boolean_literal"
            | "boolean"
            | "instanceof_expression"
            | "comparison_operator"
            | "not_operator"
            | "is_pattern_expression"
            | "is_expression" => Sort::Boolean,
            "null" | "null_literal" | "nil" | "none" | "this" | "self" => Sort::Plain,
            _ if literal(node).is_some() => Sort::Plain,
            _ if ["integer", "float", "number", "array_creation", "object_creation", "lambda", "arrow_function", "closure", "_literal"]
                .iter()
                .any(|name| kind.contains(name))
                || matches!(kind, "array" | "object" | "list" | "tuple" | "dictionary" | "set" | "class_literal") =>
            {
                Sort::Plain
            }
            _ if self.is_name(node) || is_call(node) => self.declared_sort(node),
            _ => Sort::Unknown,
        }
    }

    /// The type that this file declares a name or a function with.
    pub fn declared_type(&self, node: Node<'a>) -> Option<String> {
        let wants_function = is_call(node);
        let name = if wants_function {
            if field(node, "object").is_some() {
                return None;
            }
            field(node, "name").or_else(|| field(node, "function"))
        } else {
            Some(node)
        };
        let name = name.filter(|name| self.is_name(*name)).map(|name| text(name, self.rope))?;
        // The last one before the name, or a function anywhere.
        let mut found = None;
        let mut open = vec![self.root];
        while let Some(at) = open.pop() {
            if !wants_function && at.start_byte() > node.start_byte() {
                continue;
            }
            let is_function = ["method", "function"].iter().any(|kind| at.kind().contains(kind));
            if let Some(declared) = field(at, "type").or_else(|| field(at, "return_type")).or_else(|| field(at, "returns"))
                && is_function == wants_function
            {
                let names = named(at).into_iter().filter(|part| *part != declared && part.kind() != "parameters");
                let is_it =
                    |part: Node<'a>| self.leaf_name(part).is_some_and(|leaf| self.rope.byte_slice(leaf.byte_range()) == name.as_str());
                if names.filter(|part| self.is_name(*part) || part.kind().ends_with("declarator")).any(is_it)
                    && found.as_ref().is_none_or(|(at, _)| *at < declared.start_byte())
                {
                    found = Some((declared.start_byte(), text(declared, self.rope)));
                }
            }
            open.extend(named(at));
        }
        found.map(|(_, declared)| declared.trim_start_matches([':', ' ']).to_owned())
    }

    fn declared_sort(&self, node: Node<'a>) -> Sort {
        let Some(declared) = self.declared_type(node) else { return Sort::Unknown };
        let primitive = [
            "byte", "short", "int", "long", "char", "float", "double", "usize", "isize", "u8", "u16", "u32", "u64", "i32", "i64", "f32",
            "f64", "number",
        ];
        match declared.as_str() {
            "boolean" | "Boolean" | "bool" => Sort::Boolean,
            "void" | "()" => Sort::Nothing,
            "var" | "auto" | "any" | "unknown" | "_" => Sort::Unknown,
            name if primitive.contains(&name) => Sort::Plain,
            _ => Sort::Object,
        }
    }

    /// `CustomFoldingSurroundDescriptor.getElementsToSurround`: the nodes in the lines of a range, if they are whole.
    fn lines(&self, range: Range<usize>) -> Option<Range<usize>> {
        let is_list = |node: &Node| node.kind() == "statement_list" || node.kind() == "block" && brackets(*node).is_none();
        let parent = |node: Node<'a>| ancestors(node).skip(1).find(|node| !is_list(node));
        // `findClosestParentAfterLineBreak` and `findClosestParentBeforeLineBreak`.
        let code = trimmed_range(0..self.rope.len_bytes(), self.rope);
        let starts = |node: &Node| node.prev_sibling().is_some_and(|before| is_broken(before, *node, self.rope));
        let ends = |node: &Node| node.next_sibling().is_some_and(|after| is_broken(*node, after, self.rope));
        let (first, last) = (self.leaf(range.start)?, self.leaf(range.end - 1)?);
        let is_first = |node: Node<'a>| ancestors(node).find(|node| starts(node) || node.start_byte() <= code.start);
        let is_last = |node: Node<'a>| ancestors(node).find(|node| ends(node) || node.end_byte() >= code.end);
        let mut start = is_first(first).map(|node| if node.start_byte() <= code.start { self.root } else { node })?;
        let mut end = is_last(last).map(|node| if node.end_byte() >= code.end { self.root } else { node })?;
        let holds = |outer: Node, inner: Node| outer != inner && ancestors(inner).any(|node| node == outer);
        if holds(start, end) {
            while parent(start) != parent(end) {
                start = start.child(0)?;
            }
        } else if holds(end, start) {
            while parent(end) != parent(start) {
                end = end.child(end.child_count().checked_sub(1)?)?;
            }
        }
        let common = ancestors(start).find(|node| *node == end || holds(*node, end))?;
        if common.start_byte() == start.start_byte() && common.end_byte() == end.end_byte() {
            return Some(trimmed_range(common.byte_range(), self.rope));
        }
        if let Some(around) = parent(start).filter(|around| start.child_count() == 0 && around.start_byte() == start.start_byte()) {
            start = around;
        }
        if let Some(around) = parent(end).filter(|around| end.child_count() == 0 && around.end_byte() == end.end_byte()) {
            end = around;
        }
        (parent(start) == parent(end) && start.start_byte() < end.end_byte())
            .then(|| trimmed_range(start.start_byte()..end.end_byte(), self.rope))
    }

    /// `JsonSurroundDescriptor.getElementsToSurround`.
    fn values(&self, range: Range<usize>) -> Option<Values> {
        let mut range = range;
        let comma = |byte: u8| byte == b',' || byte.is_ascii_whitespace();
        while range.start < range.end && comma(self.rope.byte(range.start)) {
            range.start += 1;
        }
        while range.start < range.end && comma(self.rope.byte(range.end - 1)) {
            range.end -= 1;
        }
        if range.is_empty() {
            return None;
        }
        let token = |at: usize| ancestors(self.leaf(at)?).find(|node| node.child_count() == 0 || node.kind() == "string");
        let (first, last) = (token(range.start)?, token(range.end - 1)?);
        let first = if first.kind() == "string_content" { first.parent()? } else { first };
        let last = if last.kind() == "string_content" { last.parent()? } else { last };
        let (start, end) = (first.start_byte(), last.end_byte());
        let is_value = |node: &Node| node.is_named() && !matches!(node.kind(), "pair" | "comment" | "document" | "string_content");
        let around = || ancestors(first).take_while(|node| node.start_byte() == start && node.end_byte() <= end);
        let property = around().find(|node| node.kind() == "pair");
        let one = property.or_else(|| around().filter(is_value).last())?;
        if field(one.parent()?, "key") == Some(one) {
            return None;
        }
        let same = |node: &Node| if property.is_some() { node.kind() == "pair" } else { is_value(node) };
        let all: Vec<_> =
            std::iter::successors(Some(one), |node| node.next_sibling()).take_while(|node| node.end_byte() <= end).filter(same).collect();
        Some(Values {
            range: start..all.last()?.end_byte(),
            starts: all.iter().map(|node| node.start_byte()).collect(),
            are_properties: property.is_some(),
        })
    }
}

impl Syntax {
    /// What is in the bytes `range`, chosen by the user or the text of a line (`hasSelection`).
    pub fn surroundable(&self, rope: &Rope, range: Range<usize>, is_selected: bool) -> Surroundable {
        let range = trimmed_range(range, rope);
        let Some(tree) = self.tree().filter(|_| !range.is_empty()) else { return Surroundable::default() };
        let finder = Finder { rope, root: tree.root_node(), language: self.language().name };
        if finder.language == "json" {
            return Surroundable { values: finder.values(range.clone()), lines: finder.lines(range), ..Surroundable::default() };
        }
        let mut range = range;
        let mut found = finder.statements(range.clone());
        // `JavaSurroundWithStatementRangeAdjuster`: the whole statement that starts in the line.
        if found.is_none() && !is_selected {
            let first = finder.leaf(range.start).into_iter().flat_map(ancestors).take_while(|node| node.start_byte() == range.start);
            let whole = first.filter(|node| node.end_byte() > range.end).find_map(|node| finder.statements(node.byte_range()));
            if let Some((nodes, _)) = &whole {
                range = nodes[0].start_byte()..nodes[nodes.len() - 1].end_byte();
                found = whole;
            }
        }
        let statements = found.and_then(|(nodes, place)| {
            let (first, last) = (nodes.first()?, nodes.last()?);
            let declared = nodes.iter().filter(|_| place == Place::List).filter_map(|node| finder.declared(*node, *last)).collect();
            let in_function = ancestors(*first).any(|node| node.kind() == "function_definition");
            let returnable = (nodes.len() == 1 && in_function && first.kind() == "expression_statement").then(|| first.byte_range());
            let range = trimmed_range(first.start_byte()..last.end_byte(), rope);
            let inside = nodes.iter().filter(|_| matches!(place, Place::Arm { inner: Some(_), .. })).flat_map(|node| named(*node));
            let is_broken_off = |node: Node| node.is_error() || node.prev_sibling().is_some_and(|before| before.is_error());
            // A comment stays in the line of what it is after.
            let is_beside = |node: Node| is_comment(node) && node.prev_sibling().is_some_and(|before| !is_broken(before, node, rope));
            let starts = nodes
                .iter()
                .copied()
                .chain(inside)
                .filter(|node| !is_beside(*node) && !is_broken_off(*node))
                .map(|node| node.start_byte())
                .collect();
            Some(Statements { range, starts, place, declared, returnable })
        });
        Surroundable { statements, expression: finder.expression(range.clone()), lines: finder.lines(range), values: None }
    }
}
