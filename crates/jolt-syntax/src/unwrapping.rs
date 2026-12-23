// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community, for syntax trees of any language:
// - platform/lang-impl/src/com/intellij/codeInsight/unwrap/UnwrapDescriptorBase.java
// - platform/lang-impl/src/com/intellij/codeInsight/unwrap/AbstractUnwrapper.java
// - java/java-impl/src/com/intellij/codeInsight/unwrap/JavaUnwrapDescriptor.java, and the unwrappers beside it
// - python/python-code-insight/src/com/jetbrains/python/refactoring/unwrap/PyUnwrapDescriptor.java, and the unwrappers beside it
// - xml/impl/src/com/intellij/lang/xml/XmlUnwrapDescriptor.java
// - xml/impl/src/com/intellij/lang/xml/XmlEnclosingTagUnwrapper.java

//! What Unwrap/Remove can take away around a place: a statement around others, a branch, a call around its argument.

use std::collections::HashSet;
use std::ops::Range;

use ropey::Rope;
use tree_sitter::Node;

use crate::Syntax;
use crate::elements::{brackets, child, has_statements, is_call};
use crate::typing::{Literal, literal};

/// Ranges are of bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unwrapping {
    pub name: String,
    /// What it is about.
    pub whole: Range<usize>,
    /// What gives way to the parts that stay.
    pub from: Range<usize>,
    pub parts: Vec<Part>,
    /// What goes in the parts, and what takes its place.
    pub cuts: Vec<(Range<usize>, &'static str)>,
    /// Whether the parts have to be in braces of their own there.
    pub in_braces: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub range: Range<usize>,
    /// What it needs after it.
    pub end: &'static str,
}

const IFS: [&str; 2] = ["if_statement", "if_expression"];
const LAMBDAS: [&str; 9] = [
    "lambda_expression",
    "arrow_function",
    "function_expression",
    "closure_expression",
    "func_literal",
    "anonymous_function",
    "anonymous_method_expression",
    "generator_function",
    "class_body",
];
/// What a statement can be that has only an expression in it.
const AROUND: [&str; 7] = [
    "expression_statement",
    "return_statement",
    "return_expression",
    "await_expression",
    "try_expression",
    "go_statement",
    "defer_statement",
];
const DECLARATIONS: [&str; 7] = [
    "local_variable_declaration",
    "lexical_declaration",
    "variable_declaration",
    "let_declaration",
    "short_var_declaration",
    "declaration",
    "local_declaration_statement",
];

/// Statements around a body, with the word that names them.
fn construct(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "while_statement" | "while_expression" | "do_statement" => "while",
        "for_statement" | "for_expression" | "enhanced_for_statement" | "for_in_statement" | "foreach_statement" | "for_range_loop" => {
            "for"
        }
        "loop_expression" => "loop",
        "synchronized_statement" => "synchronized",
        "unsafe_block" | "unsafe_statement" => "unsafe",
        "async_block" => "async",
        "const_block" => "const",
        "lock_statement" => "lock",
        "using_statement" => "using",
        "fixed_statement" => "fixed",
        "checked_statement" => "checked",
        "with_statement" => "with",
        _ => return None,
    })
}

pub(crate) fn is_comment(node: Node) -> bool {
    literal(node) == Some(Literal::Comment)
}

pub(crate) fn is_root(node: Node) -> bool {
    node.parent().is_none()
}

fn is_field(node: Node, parent: Node, fields: &[&str]) -> bool {
    fields.iter().any(|field| parent.child_by_field_name(field) == Some(node))
}

pub(crate) fn named(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

/// The statement that `node` is or that is only it.
pub(crate) fn statement(node: Node) -> Option<Node> {
    let mut node = node;
    while let Some(parent) = node.parent().filter(|parent| parent.kind() == "expression_statement") {
        node = parent;
    }
    let parent = node.parent()?;
    (has_statements(parent) || is_root(parent) || is_bare(node)).then_some(node)
}

/// Whether a statement is the body of another without braces.
pub(crate) fn is_bare(node: Node) -> bool {
    let Some(parent) = node.parent() else { return false };
    let is_control = parent.kind().ends_with("_statement") || parent.kind() == "else_clause";
    let is_body = is_field(node, parent, &["body", "consequence", "alternative"])
        || parent.kind() == "else_clause" && node.is_named() && !is_comment(node);
    is_control && is_body && node.kind() != "else_clause" && brackets(node).is_none()
}

/// What is in a body: all of it, and its statements.
struct Contents<'a> {
    range: Range<usize>,
    statements: Vec<Node<'a>>,
}

fn contents(body: Node) -> Option<Contents> {
    if let Some((open, close)) = brackets(body).filter(|(open, _)| open.kind() == "{") {
        let first = open.next_sibling().filter(|first| *first != close)?;
        let last = close.prev_sibling()?;
        let mut statements = named(body);
        if let [list] = statements[..]
            && list.kind() == "statement_list"
        {
            statements = named(list);
        } else if let Some(list) = child(body, &["statement_list"]) {
            statements.retain(|node| *node != list);
            statements.extend(named(list));
        }
        statements.retain(|node| !is_comment(*node));
        return Some(Contents { range: first.start_byte()..last.end_byte(), statements });
    }
    if matches!(body.kind(), "empty_statement" | ";") || body.is_missing() {
        return None;
    }
    if body.kind() == "block" {
        // Python's, whose first comments are before it.
        let mut start = body;
        while let Some(before) = start.prev_sibling().filter(|before| is_comment(*before)) {
            start = before;
        }
        let statements = named(body).into_iter().filter(|node| !is_comment(*node)).collect();
        return Some(Contents { range: start.start_byte()..body.end_byte(), statements });
    }
    Some(Contents { range: body.byte_range(), statements: vec![body] })
}

fn is_expression(node: Node) -> bool {
    let ends = ["statement", "declaration", "_item", "definition", "macro_definition"];
    !ends.iter().any(|end| node.kind().ends_with(end))
}

/// The branch after the `else` of an `if`.
fn else_branch(node: Node) -> Option<Node> {
    let branch = node.child_by_field_name("alternative")?;
    if branch.kind() != "else_clause" {
        return Some(branch);
    }
    named(branch).into_iter().rfind(|child| !is_comment(*child))
}

/// The `if` that `node` is in, with a clause between or none.
fn if_around(node: Node) -> Option<Node> {
    let parent = node.parent()?;
    let parent = if parent.kind() == "else_clause" { parent.parent()? } else { parent };
    IFS.contains(&parent.kind()).then_some(parent)
}

/// The `if` and the branch if `node` is its `else` or that branch.
fn as_else(node: Node) -> Option<(Node, Node)> {
    let around = if_around(node)?;
    let branch = else_branch(around)?;
    (node == branch || node.kind() == "else").then_some((around, branch))
}

fn topmost_if(node: Node) -> Node {
    std::iter::successors(Some(node), |node| if_around(*node)).last().unwrap_or(node)
}

/// A node with the blanks before it, or its `else`.
fn with_gap(node: Node) -> Range<usize> {
    node.prev_sibling().map_or(node.start_byte(), |before| before.end_byte())..node.end_byte()
}

fn is_lambda(node: Node) -> bool {
    LAMBDAS.contains(&node.kind()) && (node.kind() != "class_body" || is_anonymous(node))
}

fn is_anonymous(node: Node) -> bool {
    node.kind() == "class_body" && node.parent().is_some_and(|parent| parent.kind() == "object_creation_expression")
}

/// `JavaAnonymousUnwrapper.findElementToExtractFrom`: the whole statement that a function without a name is in.
fn around_function(node: Node) -> Node {
    fn topmost<'a>(node: Node<'a>, is: impl Fn(Node) -> bool) -> Node<'a> {
        let around = std::iter::successors(node.parent(), |node| node.parent());
        let inside = around.take_while(|node| !is_lambda(*node) && !has_statements(*node));
        inside.filter(|node| is(*node)).last().unwrap_or(node)
    }
    let mut from = node;
    if let Some(parent) = node.parent().filter(|parent| parent.kind() == "object_creation_expression") {
        from = parent;
    }
    from = topmost(from, |node| is_call(node) || node.kind() == "object_creation_expression" && node != from);
    from = topmost(from, |node| node.kind().starts_with("assignment"));
    from = topmost(from, |node| DECLARATIONS.contains(&node.kind()));
    while let Some(parent) = from.parent().filter(|parent| AROUND.contains(&parent.kind())) {
        from = parent;
    }
    from
}

/// The initial value with `node` in it, if a declaration has only that.
fn initial_value<'a>(node: Node<'a>, declaration: Node<'a>) -> Option<Node<'a>> {
    let mut value = node;
    loop {
        let parent = value.parent()?;
        if is_field(value, parent, &["value", "right", "initializer"]) {
            let declared = named(declaration).into_iter().filter(|node| node.kind().contains("declarator")).count();
            return (declared <= 1).then_some(value);
        }
        if parent == declaration {
            return None;
        }
        value = parent;
    }
}

/// What a function's body gives, if it only does that.
fn returned(body: Node) -> Option<Node> {
    if brackets(body).is_none_or(|(open, _)| open.kind() != "{") {
        return Some(body);
    }
    let contents = contents(body)?;
    let [only] = contents.statements[..] else { return None };
    let only = if only.kind() == "expression_statement" { only.named_child(0)? } else { only };
    match only.kind() {
        "return_statement" | "return_expression" => only.named_child(0),
        // Rust's last expression.
        _ if contents.statements[0].kind() != "expression_statement" && is_expression(only) => Some(only),
        _ => None,
    }
}

struct Finder<'a> {
    rope: &'a Rope,
    language: &'static str,
    found: Vec<Unwrapping>,
}

impl<'a> Finder<'a> {
    fn text(&self, node: Node) -> String {
        self.rope.byte_slice(node.byte_range()).to_string()
    }

    /// `JavaMethodParameterUnwrapper.getDescription`.
    fn named_by(&self, node: Node) -> String {
        let text = self.text(node);
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.chars().count() > 20 {
            format!("Unwrap '{}...'", text.chars().take(17).collect::<String>())
        } else {
            format!("Unwrap '{text}'")
        }
    }

    fn add(&mut self, name: impl Into<String>, whole: Range<usize>, from: Range<usize>, parts: Vec<Part>) {
        self.found.push(Unwrapping { name: name.into(), whole, from, parts, cuts: Vec::new(), in_braces: false });
    }

    /// An expression that takes the place of the one around it.
    fn add_expression(&mut self, name: String, whole: Node, kept: Node) {
        self.add(name, whole.byte_range(), whole.byte_range(), vec![Part { range: kept.byte_range(), end: "" }]);
    }

    /// Statements that take the place of the one around them, or what it is as an expression.
    fn add_code(&mut self, name: impl Into<String>, node: Node, before: Vec<Part>, bodies: &[Node]) {
        let bodies: Vec<_> = bodies.iter().filter_map(|body| contents(*body)).collect();
        let Some(from) = statement(node) else {
            if let ([body], true) = (&bodies[..], before.is_empty())
                && let [only] = body.statements[..]
                && is_expression(only)
            {
                self.add(name, node.byte_range(), node.byte_range(), vec![Part { range: body.range.clone(), end: "" }]);
            }
            return;
        };
        let count = before.len() + bodies.iter().map(|body| body.statements.len()).sum::<usize>();
        let mut next = from.next_named_sibling();
        while next.is_some_and(is_comment) {
            next = next.and_then(|next| next.next_named_sibling());
        }
        let mut parts = before;
        let last = bodies.len();
        for (index, body) in bodies.into_iter().enumerate() {
            // An expression at a block's end is what it gives in Rust, and a statement needs its semicolon.
            let is_open = self.language == "rust"
                && (next.is_some() || index + 1 < last)
                && body.statements.last().is_some_and(|last| {
                    is_expression(*last)
                        && brackets(*last).is_none()
                        && last
                            .child(last.child_count().saturating_sub(1))
                            .is_none_or(|end| brackets(end).is_none_or(|(open, _)| open.kind() != "{"))
                });
            parts.push(Part { range: trimmed_range(body.range, self.rope), end: if is_open { ";" } else { "" } });
        }
        self.add(name, node.byte_range(), from.byte_range(), parts);
        if let Some(last) = self.found.last_mut() {
            last.in_braces = is_bare(from) && count != 1;
        }
    }

    /// What a statement does first, such as the start of a `for`, as one of its own.
    fn initial(&self, node: Node) -> Vec<Part> {
        let clause = child(node, &["for_clause"]).unwrap_or(node);
        let mut cursor = clause.walk();
        let mut range: Option<Range<usize>> = None;
        for field in ["init", "initializer", "initialize"] {
            for found in clause.children_by_field_name(field, &mut cursor) {
                if !matches!(found.kind(), "empty_statement" | ";") {
                    range = Some(range.map_or(found.start_byte(), |range| range.start)..found.end_byte());
                }
            }
        }
        let Some(range) = range else { return Vec::new() };
        let is_whole = self.language == "go" || self.rope.get_byte(range.end - 1) == Some(b';');
        vec![Part { range, end: if is_whole { "" } else { ";" } }]
    }

    fn argument(&mut self, node: Node<'a>) {
        let mut node = node;
        if node.kind() == ")"
            && let Some(before) = node.prev_sibling().filter(|before| before.is_named() && before.end_byte() == node.start_byte())
        {
            node = before;
        }
        let Some(parent) = node.parent() else { return };
        let is_argument = |node: Node| node.is_named() && !is_comment(node) && !node.kind().contains("keyword");
        if matches!(parent.kind(), "argument_list" | "arguments") && is_argument(node) {
            let Some(call) = parent
                .parent()
                .filter(|call| is_call(*call) || call.kind().ends_with("creation_expression") || call.kind() == "new_expression")
            else {
                return;
            };
            // C#'s and PHP's have a node of their own.
            let kept = if node.kind() == "argument" { named(node).into_iter().next_back().unwrap_or(node) } else { node };
            return self.add_expression(self.named_by(kept), call, kept);
        }
        let is_name = is_call(parent) && is_field(node, parent, &["function", "name"])
            || parent.kind() == "object_creation_expression" && is_field(node, parent, &["type"])
            || parent.kind() == "new_expression" && is_field(node, parent, &["constructor"]);
        if is_name && let Some(arguments) = parent.child_by_field_name("arguments") {
            let arguments: Vec<_> = named(arguments).into_iter().filter(|node| !is_comment(*node)).collect();
            if let [only] = arguments[..] {
                let start = parent.child_by_field_name("object").filter(|object| is_call(parent) && *object != node).unwrap_or(node);
                let name = self.rope.byte_slice(start.start_byte()..node.end_byte()).to_string();
                let name = if name.chars().count() > 20 { name.chars().take(17).collect::<String>() + "..." } else { name };
                self.add_expression(format!("Unwrap '{name}'"), parent, only);
            }
        }
    }

    fn branches(&mut self, node: Node, ignored: &mut HashSet<usize>) {
        let Some((around, branch)) = as_else(node) else { return };
        ignored.extend(std::iter::successors(Some(around), |node| if_around(*node)).map(|node| node.id()));
        let nested = IFS.contains(&branch.kind()).then_some(branch);
        let body =
            nested.map_or(Some(branch), |nested| nested.child_by_field_name("consequence").or_else(|| nested.child_by_field_name("body")));
        self.add_code("Unwrap 'else...'", topmost_if(around), Vec::new(), body.as_slice());
        if statement(topmost_if(around)).is_none() {
            return;
        }
        let name = "Remove 'else...'";
        if let Some(rest) = nested.and_then(else_branch) {
            self.add(name, branch.byte_range(), branch.byte_range(), vec![Part { range: rest.byte_range(), end: "" }]);
        } else {
            let clause = branch.parent().filter(|parent| parent.kind() == "else_clause").unwrap_or(branch);
            let word = clause.prev_sibling().filter(|word| word.kind() == "else").unwrap_or(clause);
            self.add(name, branch.byte_range(), with_gap(word).start..branch.end_byte(), Vec::new());
        }
    }

    fn try_statement(&mut self, node: Node) {
        let mut before = Vec::new();
        for resource in node.child_by_field_name("resources").map(named).unwrap_or_default() {
            if resource.kind() == "resource" && resource.child_by_field_name("value").is_some() {
                before.push(Part { range: resource.byte_range(), end: ";" });
            }
        }
        let is_block = |node: &Node| brackets(*node).is_some_and(|(open, _)| open.kind() == "{");
        let mut bodies: Vec<_> = named(node).into_iter().filter(is_block).take(1).collect();
        if let Some(clause) = child(node, &["finally_clause"]) {
            bodies.extend(named(clause).into_iter().filter(is_block));
        }
        self.add_code("Unwrap 'try...'", node, before, &bodies);
    }

    /// `JavaAnonymousUnwrapper` and `JavaLambdaUnwrapper`.
    fn function(&mut self, node: Node<'a>) {
        let (name, body) = if is_anonymous(node) {
            let methods: Vec<_> = named(node).into_iter().filter(|child| child.kind() == "method_declaration").collect();
            if methods.len() > 1 {
                return;
            }
            // JavaBundle `unwrap.anonymous`.
            ("anonymous\u{2026}", methods.first().and_then(|method| method.child_by_field_name("body")))
        } else {
            let name = match node.kind() {
                "closure_expression" => "closure...",
                "func_literal" => "func...",
                "function_expression" | "anonymous_function" | "generator_function" => "function...",
                "anonymous_method_expression" => "delegate...",
                _ => "lambda...",
            };
            (name, node.child_by_field_name("body").or_else(|| named(node).into_iter().next_back()))
        };
        let name = format!("Unwrap '{name}'");
        let from = around_function(node);
        let Some(body) = body else {
            if let Some(from) = statement(from) {
                self.add(name, from.byte_range(), from.byte_range(), Vec::new());
            }
            return;
        };
        let given = returned(body);
        if DECLARATIONS.contains(&from.kind())
            && let (Some(given), Some(value)) = (given, initial_value(node, from))
        {
            return self.add(name, from.byte_range(), value.byte_range(), vec![Part { range: given.byte_range(), end: "" }]);
        }
        if let Some(whole) = statement(from) {
            if brackets(body).is_some_and(|(open, _)| open.kind() == "{") {
                return self.add_code(name, from, Vec::new(), &[body]);
            }
            let end = if self.language == "go" { "" } else { ";" };
            return self.add(name, from.byte_range(), whole.byte_range(), vec![Part { range: body.byte_range(), end }]);
        }
        if from.parent().is_some_and(is_lambda) {
            self.add_expression(name, from, body);
        } else if let Some(given) = given {
            self.add_expression(name, from, given);
        }
    }

    /// `JavaSwitchExpressionUnwrapper`, and `JavaSwitchStatementUnwrapper` for the labels that name their one result.
    fn arm(&mut self, node: Node) {
        let around = std::iter::successors(node.parent(), |node| node.parent())
            .find(|node| node.kind().contains("switch_") && !node.kind().ends_with("block") || node.kind() == "match_expression");
        let body = node.child_by_field_name("value").or_else(|| named(node).into_iter().next_back());
        let (Some(around), Some(body)) = (around, body) else { return };
        let is_statement = statement(around).is_some();
        let name = match self.language {
            "rust" => "Unwrap 'match...'",
            _ if is_statement => "Unwrap 'switch' statement",
            _ => "Unwrap 'switch' expression",
        };
        let body = if is_statement || body.kind() != "expression_statement" { body } else { body.named_child(0).unwrap_or(body) };
        self.add_code(name, around, Vec::new(), &[body]);
    }

    /// `JavaSwitchStatementUnwrapper`: the statements after a label, and after the next ones as long as they go on.
    fn case(&mut self, node: Node) {
        let is_switch = |node: &Node| {
            node.kind().contains("switch")
                && !node.kind().contains("block")
                && !node.kind().contains("body")
                && !node.kind().contains("case")
                && node.kind() != "switch_section"
                && node.kind() != "switch_default"
                || node.kind() == "select_statement"
        };
        let Some(around) = std::iter::successors(node.parent(), |node| node.parent()).find(is_switch) else { return };
        let Some(from) = statement(around) else { return };
        let is_break = |node: Node| node.kind() == "break_statement" && node.named_child_count() == 0;
        let (mut runs, mut run): (Vec<Range<usize>>, Option<Range<usize>>) = (Vec::new(), None);
        let mut kept = Vec::new();
        let mut group = Some(node);
        'groups: while let Some(at) = group {
            let mut goes_on = !matches!(self.language, "go" | "c_sharp");
            runs.extend(run.take());
            for statement in after_label(at) {
                if is_break(statement) {
                    break 'groups;
                }
                if statement.kind() == "fallthrough_statement" {
                    goes_on = true;
                    continue;
                }
                let is_block = brackets(statement).is_some_and(|(open, _)| open.kind() == "{");
                if is_block {
                    runs.extend(run.take());
                    let mut cursor = statement.walk();
                    let inner: Vec<_> = statement.children(&mut cursor).filter(|child| child.is_named()).collect();
                    for inner in inner {
                        if is_break(inner) {
                            break 'groups;
                        }
                        kept.push(inner);
                        run = Some(run.map_or(inner.start_byte(), |run| run.start)..inner.end_byte());
                    }
                    runs.extend(run.take());
                    continue;
                }
                kept.push(statement);
                run = Some(run.map_or(statement.start_byte(), |run| run.start)..statement.end_byte());
                if matches!(statement.kind(), "break_statement" | "continue_statement" | "throw_statement" | "return_statement") {
                    break 'groups;
                }
            }
            if !goes_on {
                break;
            }
            group = at.next_named_sibling();
            while group.is_some_and(is_comment) {
                group = group.and_then(|group| group.next_named_sibling());
            }
        }
        runs.extend(run.take());
        let mut cuts = Vec::new();
        let mut open = kept;
        while let Some(node) = open.pop() {
            let is_other = construct(node.kind()).is_some() || is_switch(&node) || is_lambda(node) || node.kind() == "select_statement";
            if is_break(node) {
                cuts.push((node.byte_range(), if is_bare(node) { "{}" } else { "" }));
            } else if !is_other {
                open.extend(named(node));
            }
        }
        cuts.sort_by_key(|cut| cut.0.start);
        let mut parts = self.initial(around);
        parts.extend(runs.into_iter().map(|range| Part { range: trimmed_range(range, self.rope), end: "" }));
        let name = if around.kind() == "select_statement" { "Unwrap 'select' statement" } else { "Unwrap 'switch' statement" };
        let in_braces = is_bare(from) && parts.len() != 1;
        self.found.push(Unwrapping { name: name.into(), whole: around.byte_range(), from: from.byte_range(), parts, cuts, in_braces });
    }

    /// `JavaPolyadicExpressionUnwrapper`: one of what an operator joins, of any number.
    fn operand(&mut self, node: Node<'a>) {
        let Some(parent) = node.parent().filter(|parent| parent.kind() == "binary_expression" && node.is_named()) else { return };
        let operator = |node: Node| node.child_by_field_name("operator").map(|operator| self.text(operator));
        let own = operator(parent);
        if node.kind() == "binary_expression" && operator(node) == own && parent.child_by_field_name("left") == Some(node) {
            return;
        }
        let is_more = |at: Node<'a>| {
            at.parent().filter(|up| up.kind() == "binary_expression" && operator(*up) == own && up.child_by_field_name("left") == Some(at))
        };
        let whole = std::iter::successors(Some(parent), |at| is_more(*at)).last().unwrap_or(parent);
        self.add_expression(self.named_by(node), whole, node);
    }

    fn at_node(&mut self, node: Node<'a>, before: Option<Node<'a>>, ignored: &mut HashSet<usize>) {
        if ignored.contains(&node.id()) {
            return;
        }
        let kind = node.kind();
        let parent = node.parent();
        if kind == "array_initializer"
            && let Some(parent) = parent.filter(|parent| parent.kind() == "array_creation_expression")
            && parent.parent().is_some_and(|around| around.kind() == "variable_declarator")
        {
            // JavaBundle `unwrap.array.initializer`.
            self.add_expression("Unwrap array initializer".into(), parent, node);
        }
        self.argument(node);
        self.branches(node, ignored);
        if IFS.contains(&kind) && as_else(node).is_none() {
            let body = node.child_by_field_name("consequence").or_else(|| node.child_by_field_name("body"));
            self.add_code("Unwrap 'if...'", node, self.initial(node), body.as_slice());
        }
        if let Some(name) = construct(kind) {
            let body = node.child_by_field_name("body").or_else(|| named(node).into_iter().rfind(|child| !is_comment(*child)));
            self.add_code(format!("Unwrap '{name}...'"), node, self.initial(node), body.as_slice());
        }
        if brackets(node).is_some_and(|(open, _)| open.kind() == "{")
            && has_statements(node)
            && let Some(from) = statement(node)
            && (from != node || parent.is_some_and(|parent| has_statements(parent) || is_root(parent)))
        {
            self.add_code("Unwrap braces", node, Vec::new(), &[node]);
        }
        if matches!(kind, "try_statement" | "try_with_resources_statement") {
            self.try_statement(node);
        }
        if kind == "catch_clause"
            && let Some(parent) = parent
            && (named(parent).iter().filter(|child| child.kind() == "catch_clause").count() > 1
                || parent.child_by_field_name("resources").is_some())
        {
            self.add("Remove 'catch...'", node.byte_range(), with_gap(node), Vec::new());
        }
        if is_lambda(node) {
            self.function(node);
        } else if let Some(class) = child(node, &["class_body"]).filter(|class| is_anonymous(*class))
            && before.is_some_and(|before| before != class && before.kind() != "new")
        {
            // Its name and arguments belong to it.
            self.function(class);
        }
        if let Some(parent) = parent.filter(|parent| matches!(parent.kind(), "ternary_expression" | "conditional_expression")) {
            let alternative = parent.child_by_field_name("alternative");
            let kept = if alternative == Some(node) {
                alternative
            } else {
                parent.child_by_field_name("consequence").or_else(|| parent.child_by_field_name("body"))
            };
            if let Some(kept) = kept {
                self.add_expression("Unwrap 'f ? a : b'".into(), parent, kept);
            }
        }
        self.operand(node);
        match kind {
            "switch_rule" | "match_arm" | "switch_expression_arm" => self.arm(node),
            _ if is_group(node) => self.case(node),
            _ => {}
        }
        if let Some(parent) = parent.filter(|parent| parent.kind() == "type_arguments" && node.is_named() && node.kind() != "wildcard")
            && let Some(around) = parent.parent().filter(|around| around.kind() == "generic_type")
        {
            self.add_expression(self.named_by(node), around, node);
        }
        self.tag(node);
    }

    /// `XmlEnclosingTagUnwrapper`.
    fn tag(&mut self, node: Node) {
        if !matches!(node.kind(), "element" | "jsx_element" | "jsx_self_closing_element" | "script_element" | "style_element") {
            return;
        }
        let opening = if node.kind() == "jsx_self_closing_element" { Some(node) } else { node.child(0) };
        let name = opening.and_then(|tag| tag.child_by_field_name("name").or_else(|| child(tag, &["tag_name"])));
        let Some(name) = name.map(|name| self.text(name)) else { return };
        let closing =
            node.child(node.child_count().saturating_sub(1)).filter(|tag| matches!(tag.kind(), "end_tag" | "jsx_closing_element"));
        let mut parts = Vec::new();
        if let (Some(opening), Some(closing)) = (opening, closing) {
            let range = trimmed_range(opening.end_byte()..closing.start_byte(), self.rope);
            if !range.is_empty() {
                parts.push(Part { range, end: "" });
            }
        }
        // Outside of other tags only one can be there.
        let is_inside = node.parent().is_some_and(|parent| matches!(parent.kind(), "jsx_element" | "jsx_fragment"));
        if node.kind().starts_with("jsx") && !is_inside {
            let is_one = |parts: &[Part]| {
                parts.len() == 1 && named(node).iter().any(|child| child.kind().starts_with("jsx") && child.byte_range() == parts[0].range)
            };
            if !is_one(&parts) {
                return;
            }
        }
        // XmlBundle `xml.action.unwrap.enclosing.tag.name.description`.
        self.add(format!("Remove enclosing tag: {name}"), node.byte_range(), node.byte_range(), parts);
    }

    /// `PyUnwrapDescriptor`; `from` is where the walk came from.
    fn at_python(&mut self, node: Node<'a>, from: Option<Node>) {
        let body = |node: Node<'a>| {
            node.child_by_field_name("body").or_else(|| node.child_by_field_name("consequence")).or_else(|| child(node, &["block"]))
        };
        let does_something = |node: Node<'a>| {
            body(node).is_some_and(|body| {
                named(body).iter().filter(|node| !is_comment(**node)).any(|node| node.kind() != "pass_statement") || named(body).len() > 1
            })
        };
        let clause = |kind: &str| named(node).into_iter().find(|child| child.kind() == kind).and_then(body);
        // PyCodeInsightBundle `unwrap.if` and those after it.
        let is_loop = |name: &str| format!("Unwrap {name}\u{2026}");
        match node.kind() {
            "if_statement" if does_something(node) => {
                if !from.is_some_and(|from| matches!(from.kind(), "elif_clause" | "else_clause")) {
                    self.add_code(is_loop("if"), node, Vec::new(), body(node).as_slice());
                }
            }
            "while_statement" | "for_statement" if does_something(node) => {
                let bodies: Vec<_> = body(node).into_iter().chain(clause("else_clause")).collect();
                self.add_code(is_loop(node.kind().trim_end_matches("_statement")), node, Vec::new(), &bodies);
            }
            "with_statement" if does_something(node) => self.add_code(is_loop("with"), node, Vec::new(), body(node).as_slice()),
            "try_statement" => {
                let bodies: Vec<_> = body(node).into_iter().chain(clause("else_clause")).chain(clause("finally_clause")).collect();
                self.add_code(is_loop("try"), node, Vec::new(), &bodies);
            }
            "elif_clause" | "else_clause" => {
                let Some(around) = node.parent() else { return };
                let is_else = node.kind() == "else_clause";
                let word = if is_else { "else" } else { "elif" };
                if is_else {
                    self.add(format!("Remove {word}\u{2026}"), node.byte_range(), with_gap(node), Vec::new());
                } else if !does_something(node) {
                    return;
                }
                self.add_code(is_loop(word), around, Vec::new(), body(node).as_slice());
                if !is_else {
                    self.add(format!("Remove {word}\u{2026}"), node.byte_range(), with_gap(node), Vec::new());
                }
            }
            _ => {}
        }
    }
}

/// One or more labels with what comes after them.
pub(crate) fn is_group(node: Node) -> bool {
    let kinds = [
        "switch_block_statement_group",
        "switch_case",
        "switch_default",
        "case_statement",
        "default_statement",
        "expression_case",
        "type_case",
        "default_case",
        "communication_case",
        "switch_section",
    ];
    kinds.contains(&node.kind())
}

/// The statements and comments after a label.
pub(crate) fn after_label(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    let children: Vec<_> = node.children(&mut cursor).collect();
    let colon = children.iter().rposition(|child| child.kind() == ":").map_or(0, |at| at + 1);
    let mut found: Vec<_> = children[colon..].iter().copied().filter(|child| child.is_named()).collect();
    if let [list] = found[..]
        && list.kind() == "statement_list"
    {
        found = named(list);
    }
    found
}

pub(crate) fn trimmed_range(range: Range<usize>, rope: &Rope) -> Range<usize> {
    let mut range = range;
    while range.start < range.end && rope.get_byte(range.end - 1).is_some_and(|byte| byte.is_ascii_whitespace()) {
        range.end -= 1;
    }
    while range.start < range.end && rope.get_byte(range.start).is_some_and(|byte| byte.is_ascii_whitespace()) {
        range.start += 1;
    }
    range
}

impl Syntax {
    pub fn can_unwrap(&self) -> bool {
        matches!(
            self.language().name,
            "rust" | "c" | "cpp" | "java" | "javascript" | "typescript" | "tsx" | "go" | "c_sharp" | "php" | "python" | "html"
        )
    }

    /// What can be unwrapped or removed around the byte `at`, from the innermost out. What a selection `from` there ends with
    /// counts for it.
    pub fn unwrappings(&self, rope: &Rope, at: usize, from: Option<usize>) -> Vec<Unwrapping> {
        let Some(tree) = self.tree().filter(|_| self.can_unwrap()) else { return Vec::new() };
        let root = tree.root_node();
        // `findTargetElement`.
        let leaf = |at: usize| root.descendant_for_byte_range(at, (at + 1).min(rope.len_bytes()));
        let selected = from.filter(|from| *from < at).and_then(leaf).filter(|leaf| leaf.end_byte() == at);
        let mut node = selected.or_else(|| leaf(at));
        let place = at;
        // Between a label's statements and the next label.
        if let Some(body) = node
            && (body.kind().contains("switch") || body.kind() == "compound_statement")
        {
            node = named(body).into_iter().rfind(|group| is_group(*group) && group.start_byte() <= place).or(node);
        }
        let mut finder = Finder { rope, language: self.language().name, found: Vec::new() };
        let mut ignored = HashSet::new();
        let mut before = None;
        while let Some(at) = node {
            if finder.language == "python" {
                finder.at_python(at, before);
            } else {
                finder.at_node(at, before, &mut ignored);
            }
            before = Some(at);
            node = at.parent();
        }
        finder.found
    }
}
