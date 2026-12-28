// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community, for syntax trees of any language:
// - platform/lang-api/src/com/intellij/codeInsight/editorActions/moveUpDown/StatementUpDownMover.java
// - java/java-frontback-impl/src/com/intellij/codeInsight/editorActions/moveUpDown/JavaStatementMover.java
// - java/java-frontback-impl/src/com/intellij/codeInsight/editorActions/moveUpDown/JavaDeclarationMover.java
// - java/java-frontback-impl/src/com/intellij/codeInsight/editorActions/moveUpDown/JavaCaseBlockMover.java
// - java/java-frontback-impl/src/com/intellij/codeInsight/editorActions/moveUpDown/JavaCatchBlockMover.java
// - json/src/com/intellij/json/editor/lineMover/JsonLineMover.java
// - plugins/kotlin/base/code-insight/minimal/src/org/jetbrains/kotlin/idea/codeInsight/upDownMover/KotlinDeclarationMover.java
// - plugins/kotlin/base/code-insight/minimal/src/org/jetbrains/kotlin/idea/codeInsight/upDownMover/KotlinExpressionMover.kt

//! Which lines Move Statement moves, and past which others.

mod elements;
mod python;
mod yaml;

use std::ops::Range;

use ropey::Rope;
use tree_sitter::Node;

use crate::Syntax;
use crate::elements::{brackets, child};
use crate::typing::{Literal, is_interpolation, literal};

pub use elements::element_movement;

/// Where lines get their indentation from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Indent {
    /// As that line has it.
    Like(usize),
    /// A level more than that line.
    Deeper(usize),
}

/// Where statements can go.
#[derive(Clone, Copy)]
enum Place<'a> {
    /// In a block, before a statement in it.
    In(Node<'a>, Option<Node<'a>>),
    /// Beside a statement that is a branch by itself.
    Beside(Node<'a>),
}

/// What becomes of the blank lines between lines that change places.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Between {
    Stays,
    /// `moveIntoBlock`: none.
    Goes,
    /// `moveOutOfBlock`: a blank line.
    Blank,
}

/// Lines that change places (`MoveInfo`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moved {
    pub own: Range<usize>,
    /// Those that they pass; none if only their indentation changes.
    pub other: Range<usize>,
    pub between: Between,
    pub indent: Option<Indent>,
    pub other_indent: Option<Indent>,
    /// The separators that change with the order: bytes, in order, and what replaces them.
    pub edits: Vec<(Range<usize>, &'static str)>,
    /// A `pass` that isn't needed any more.
    pub removed: Option<usize>,
    /// Leaves a `pass` where the lines were.
    pub leaves_pass: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Movement {
    /// `prohibitMove`.
    Prohibited,
    Lines(Moved),
    /// A branch without braces is to get them, by these edits, before the lines go into it.
    Surround([(usize, &'static str); 2]),
}

fn passes(own: Range<usize>, other: Range<usize>) -> Moved {
    let (between, edits) = (Between::Stays, Vec::new());
    Moved { own, other, between, indent: None, other_indent: None, edits, removed: None, leaves_pass: false }
}

/// The languages whose trees these rules know. The others move line by line.
const LANGUAGES: [&str; 11] = ["rust", "go", "java", "javascript", "typescript", "tsx", "c", "cpp", "c_sharp", "php", "json"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Statements, which go in and out of blocks.
    Code,
    /// The branches of a `switch`.
    Cases,
    /// Declarations.
    Members,
    /// Elements in brackets with commas between.
    Items,
}

struct Text<'a> {
    rope: &'a Rope,
    root: Node<'a>,
    language: &'static str,
}

fn is_branch(node: Node) -> bool {
    [
        "switch_block_statement_group",
        "switch_rule",
        "switch_case",
        "switch_default",
        "switch_section",
        "case_statement",
        "default_statement",
        "expression_case",
        "type_case",
        "communication_case",
        "default_case",
    ]
    .contains(&node.kind())
}

fn is_block(node: Node) -> bool {
    ["block", "statement_block", "compound_statement", "constructor_body"].contains(&node.kind())
}

fn is_attribute(node: Node) -> bool {
    node.kind() == "attribute_item"
}

fn is_comment(node: Node) -> bool {
    literal(node) == Some(Literal::Comment)
}

fn is_import(node: Node) -> bool {
    ["import_declaration", "use_declaration", "package_clause", "package_declaration", "using_directive"].contains(&node.kind())
}

/// `findGuard`: a method, a class or the like, which statements don't leave or enter.
fn is_guard(node: Node) -> bool {
    let name = node.kind();
    let declares = ["_item", "_declaration", "_definition"].iter().any(|end| name.ends_with(end));
    let kinds =
        ["function", "method", "constructor", "class", "interface", "struct", "enum", "trait", "impl", "mod_", "namespace", "record"];
    declares && kinds.iter().any(|kind| name.contains(kind))
}

/// A function that is a value.
fn is_closure(node: Node) -> bool {
    ["closure_expression", "arrow_function", "function_expression", "func_literal", "lambda_expression", "anonymous_function"]
        .contains(&node.kind())
}

fn parents(node: Node) -> impl Iterator<Item = Node> {
    std::iter::successors(Some(node), |node| node.parent())
}

fn children(node: Node) -> Vec<Node> {
    node.children(&mut node.walk()).collect()
}

/// A block's list of statements may be a node of its own.
fn home(node: Node) -> Node {
    if node.kind() == "statement_list" { node.parent().unwrap_or(node) } else { node }
}

impl<'a> Text<'a> {
    fn line(&self, byte: usize) -> usize {
        self.rope.byte_to_line(byte)
    }

    fn start(&self, line: usize) -> usize {
        self.rope.line_to_byte(line.min(self.rope.len_lines()))
    }

    /// Without its line break.
    fn end(&self, line: usize) -> usize {
        self.trimmed(self.start(line)..self.start(line + 1), |byte| matches!(byte, b'\n' | b'\r')).end
    }

    fn trimmed(&self, mut range: Range<usize>, drop: impl Fn(u8) -> bool) -> Range<usize> {
        while range.end > range.start && drop(self.rope.byte(range.end - 1)) {
            range.end -= 1;
        }
        range
    }

    /// `maxLine`: a line break at the text's end starts no line.
    fn line_count(&self) -> usize {
        let count = self.rope.len_lines();
        count - usize::from(self.rope.line(count - 1).len_bytes() == 0)
    }

    fn text(&self, range: Range<usize>) -> String {
        self.rope.byte_slice(range).to_string()
    }

    fn is_blank(&self, line: usize) -> bool {
        self.first(self.start(line)..self.start(line + 1)).is_none()
    }

    fn first(&self, range: Range<usize>) -> Option<usize> {
        let mut bytes = self.rope.bytes_at(range.start).take(range.len());
        bytes.position(|byte| !byte.is_ascii_whitespace()).map(|index| range.start + index)
    }

    fn last(&self, range: Range<usize>) -> Option<usize> {
        let range = self.trimmed(range, |byte| byte.is_ascii_whitespace());
        (!range.is_empty()).then(|| range.end - 1)
    }

    /// The token at a byte, a string or a comment being one.
    fn leaf(&self, byte: usize) -> Option<Node<'a>> {
        let node = self.root.descendant_for_byte_range(byte, byte + 1)?;
        let around = parents(node).take_while(|node| !is_interpolation(*node));
        Some(around.filter(|node| literal(*node).is_some()).last().unwrap_or(node))
    }

    fn range(&self, node: Node) -> Range<usize> {
        self.trimmed(node.byte_range(), |byte| byte.is_ascii_whitespace())
    }

    fn lines(&self, node: Node) -> Range<usize> {
        let range = self.range(node);
        self.line(range.start)..self.line(range.end.saturating_sub(1).max(range.start)) + 1
    }

    fn lines_of(&self, nodes: (Node, Node)) -> Range<usize> {
        self.lines(nodes.0).start..self.lines(nodes.1).end
    }

    /// Whether nothing else is on the nodes' lines.
    fn owns_lines(&self, nodes: (Node, Node)) -> bool {
        let lines = self.lines_of(nodes);
        let end = self.range(nodes.1).end;
        let rest = self.text(end..self.end(lines.end - 1).max(end));
        let rest = rest.trim_start_matches([',', ';', ' ', '\t']);
        self.first(self.start(lines.start)..self.range(nodes.0).start).is_none()
            && (rest.is_empty() || rest.starts_with("//") || rest.starts_with("/*") && rest.trim_end().ends_with("*/"))
    }

    fn kind(&self, node: Node) -> Option<Kind> {
        let name = node.kind();
        if node.id() == self.root.id() {
            let script = matches!(self.language, "javascript" | "typescript" | "tsx" | "php");
            return (self.language != "json").then_some(if script { Kind::Code } else { Kind::Members });
        }
        if is_block(node) && child(node, &["case_statement"]).is_some() {
            return Some(Kind::Cases);
        }
        if is_block(node) || name == "statement_list" || is_branch(node) {
            return Some(Kind::Code);
        }
        let switches =
            ["switch_block", "switch_body", "expression_switch_statement", "type_switch_statement", "select_statement"].contains(&name);
        if switches {
            return Some(Kind::Cases);
        }
        let members = [
            "declaration_list",
            "class_body",
            "interface_body",
            "enum_body_declarations",
            "annotation_type_body",
            "object_type",
            "interface_type",
            "const_declaration",
            "var_spec_list",
            "import_spec_list",
        ];
        if members.contains(&name) || name == "field_declaration_list" && self.language != "rust" {
            return Some(Kind::Members);
        }
        let other = ["parenthesized", "token_tree", "subscript", "template", "tuple_type"];
        (brackets(node).is_some() && !other.iter().any(|part| name.contains(part))).then_some(Kind::Items)
    }

    /// What a container has in it, with the comments.
    fn contents(&self, node: Node<'a>) -> Vec<Node<'a>> {
        let mut nodes = children(node);
        if is_branch(node) {
            let colon = nodes.iter().position(|child| matches!(child.kind(), ":" | "->"));
            nodes.drain(..colon.map_or(nodes.len(), |colon| colon + 1));
        } else if self.kind(node) == Some(Kind::Cases) {
            nodes.retain(|child| is_branch(*child));
        }
        if let [only] = nodes[..]
            && only.kind() == "statement_list"
        {
            return self.contents(only);
        }
        nodes.retain(|child| child.is_named() && child.kind() != "statement_list");
        nodes
    }

    /// The statements in a block, whose list may be a node of its own.
    fn statements(&self, block: Node<'a>) -> Vec<Node<'a>> {
        child(block, &["statement_list"]).map_or_else(|| self.contents(block), |list| self.contents(list))
    }

    fn near(&self, one: Node, other: Node) -> bool {
        self.lines(one).end >= self.lines(other).start
    }

    /// What goes along with what is after it: an attribute, a doc comment.
    fn is_attached(&self, node: Node, kind: Kind) -> bool {
        let is_doc = || {
            let start = self.text(self.range(node)).chars().take(3).collect::<String>();
            matches!(start.as_str(), "///" | "/**") || self.language == "go"
        };
        is_attribute(node) || is_comment(node) && kind != Kind::Code && (kind == Kind::Members || self.language != "go") && is_doc()
    }

    /// The nodes `first..=last` with what belongs to them (`extractCommentRange`).
    fn unit(&self, contents: &[Node<'a>], first: usize, last: usize, kind: Kind) -> (usize, usize) {
        let (mut first, mut last) = (first, last);
        // Labels without statements go with the next ones.
        let falls_through = |node: Node<'a>| is_branch(node) && self.statements(node).is_empty();
        // A comment before a declaration, too, if the caret is on it.
        let comment = |index: usize| is_comment(contents[index]) || is_attribute(contents[index]);
        let owner = (last..contents.len())
            .find(|index| !comment(*index) || contents.get(index + 1).is_none_or(|next| !self.near(contents[*index], *next)));
        if let Some(owner) = owner.filter(|owner| kind == Kind::Members && comment(last) && !comment(*owner)) {
            last = owner;
            while first > 0 && comment(first - 1) && self.near(contents[first - 1], contents[first]) {
                first -= 1;
            }
        }
        let leads = |node: Node<'a>| self.is_attached(node, kind) && !(kind == Kind::Members && is_comment(node)) || falls_through(node);
        while last + 1 < contents.len() && leads(contents[last]) && self.near(contents[last], contents[last + 1]) {
            last += 1;
        }
        // `expandCommentsInRange`.
        if self.language == "json" && contents[first..=last].iter().all(|node| is_comment(*node)) {
            while last + 1 < contents.len() && is_comment(contents[last + 1]) && self.near(contents[last], contents[last + 1]) {
                last += 1;
            }
            while first > 0 && is_comment(contents[first - 1]) && self.near(contents[first - 1], contents[first]) {
                first -= 1;
            }
        }
        while first > 0
            && (self.is_attached(contents[first - 1], kind) || falls_through(contents[first - 1]))
            && self.near(contents[first - 1], contents[first])
        {
            first -= 1;
        }
        (first, last)
    }

    /// What is passed, with all the comments before it, and nothing of what moves.
    fn passed(&self, contents: &[Node<'a>], index: usize, own: (usize, usize), kind: Kind) -> (usize, usize) {
        let (mut first, last) = self.unit(contents, index, index, kind);
        while kind == Kind::Members && first > 0 && is_comment(contents[first - 1]) && self.near(contents[first - 1], contents[first]) {
            first -= 1;
        }
        if index > own.1 { (first.max(own.1 + 1), last) } else { (first, last.min(own.0.saturating_sub(1))) }
    }

    /// `expandLineRangeToCoverPsiElements`, until nothing changes: the lines, and what is around all in them.
    fn expanded(&self, mut lines: Range<usize>) -> Option<(Range<usize>, Node<'a>, Node<'a>, Node<'a>)> {
        loop {
            let bytes = self.start(lines.start)..self.start(lines.end);
            let first = self.leaf(self.first(bytes.clone())?)?;
            let mut last = self.leaf(self.last(bytes)?)?;
            // Not a comment after the code, nor the semicolon between an enum's constants and members.
            let ends_constants =
                |node: Node| node.kind() == ";" && node.parent().is_some_and(|parent| parent.kind() == "enum_body_declarations");
            while (is_comment(last) || ends_constants(last)) && last.id() != first.id() {
                let line = self.start(self.line(last.start_byte()));
                let Some(before) = self.last(line..last.start_byte()) else { break };
                last = self.leaf(before)?;
            }
            let around = parents(first).find(|node| node.start_byte() <= last.start_byte() && last.end_byte() <= node.end_byte())?;
            if around.id() == self.root.id() || around.id() == first.id() {
                return Some((lines, around, first, last));
            }
            let part = |leaf: Node<'a>| parents(leaf).take_while(|node| node.id() != around.id()).last().unwrap_or(leaf);
            let covered = self.lines_of((part(first), part(last)));
            let next = lines.start.min(covered.start)..lines.end.max(covered.end);
            if next == lines {
                return Some((lines, around, first, last));
            }
            lines = next;
        }
    }

    /// The nearest container with both tokens in what it contains, that, and which of them they are in.
    #[allow(clippy::type_complexity)]
    fn selected(&self, around: Node<'a>, first: Node<'a>, last: Node<'a>) -> Option<(Node<'a>, Kind, Vec<Node<'a>>, (usize, usize))> {
        parents(around).find_map(|node| {
            let kind = self.kind(node)?;
            let contents = self.contents(node);
            let of = |leaf: Node| {
                let within = |node: &Node| node.start_byte() <= leaf.start_byte() && leaf.start_byte() < node.end_byte();
                contents.iter().position(within)
            };
            let from = of(first)?;
            // Not the comma or semicolon after it.
            let separates = matches!(last.kind(), "," | ";");
            let to = of(last).filter(|index| !separates || contents[*index].start_byte() < last.start_byte());
            let to = to.or_else(|| contents.iter().rposition(|node| separates && node.end_byte() <= last.start_byte()))?;
            // A semicolon by itself is after nothing.
            let to = to.max(from);
            // Declarations in a script are as elsewhere.
            let declares = |node: &Node| is_guard(*node) || node.kind() == "export_statement" && children(*node).into_iter().any(is_guard);
            let kind = if node.id() == self.root.id() && contents[from..=to].iter().any(declares) { Kind::Members } else { kind };
            Some((node, kind, contents, (from, to)))
        })
    }

    /// `JavaCatchBlockMover`.
    fn catch_section(&self, selection: Range<usize>, down: bool) -> Option<Movement> {
        let leaf = self.leaf(selection.start)?;
        let sections = |node: Node<'a>| children(node).into_iter().filter(|child| child.kind() == "catch_clause").collect::<Vec<_>>();
        let around = parents(leaf).take_while(|node| !is_guard(*node)).find(|node| node.kind().starts_with("try_"))?;
        let sections = sections(around);
        let selected = |section: &Node| {
            let start = section.start_byte();
            selection.contains(&start) || (start..start + "catch".len()).contains(&selection.start)
        };
        let first = sections.iter().position(selected)?;
        let last = sections.iter().rposition(selected)?;
        let starts_line = |section: &Node| self.first(self.start(self.line(section.start_byte()))..section.start_byte()).is_none();
        let alike = sections.len() > 1 && sections.iter().all(|section| starts_line(section) == starts_line(&sections[0]));
        // Not from within a statement before them.
        let in_block =
            parents(leaf).take_while(|node| node.id() != around.id()).any(|node| self.kind(node) == Some(Kind::Code) && leaf.kind() != "}");
        let next = if down { sections.get(last + 1) } else { first.checked_sub(1).map(|index| &sections[index]) };
        let Some(next) = next.filter(|_| alike && !in_block) else { return Some(Movement::Prohibited) };
        let (mut own, mut other) = (self.lines_of((sections[first], sections[last])), self.lines(*next));
        if if down { own.end > other.start } else { other.end > own.start } {
            // The line of a brace is also the one of the next section.
            own.end -= 1;
            other.end -= 1;
        }
        Some(Movement::Lines(passes(own, other)))
    }

    fn movement(&self, lines: Range<usize>, selection: Option<Range<usize>>, down: bool) -> Option<Movement> {
        let from = self.first(self.start(lines.start)..self.end(lines.start)).unwrap_or(self.start(lines.start));
        if let Some(movement) = self.catch_section(selection.unwrap_or(from..self.end(lines.end - 1)), down) {
            return Some(movement);
        }
        if let Some(movement) = self.closing_brace(&lines, down) {
            return Some(movement);
        }
        let selected = lines.clone();
        let (lines, around, first, last) = self.expanded(lines)?;
        let (container, kind, contents, (first, last)) = self.selected(around, first, last)?;
        let covered = self.lines_of((contents[first], contents[last]));
        // `isInsideDeclaration`: from any line before the body of a declaration, and from any that starts or ends a part
        // of a statement.
        let body = contents[first].child_by_field_name("body").map(|body| self.lines(body).start + 1);
        let in_header = first == last && is_guard(contents[first]) && body.is_none_or(|body| lines.start < body);
        if covered.start != lines.start && covered.end != lines.end && !in_header && (kind != Kind::Code || lines == selected) {
            return None;
        }
        let (first, last) = self.unit(&contents, first, last, kind);
        if !self.owns_lines((contents[first], contents[last])) {
            return None;
        }
        // A comment by itself moves as the lines that it is.
        if kind == Kind::Members && contents[first..=last].iter().all(|node| is_comment(*node)) {
            return None;
        }
        // With blank lines that are selected.
        let own = self.lines_of((contents[first], contents[last]));
        let own = own.start.min(selected.start)..own.end.max(selected.end);
        if if down { own.end >= self.line_count() } else { own.start == 0 } {
            return Some(Movement::Prohibited);
        }
        let own_nodes = &contents[first..=last];
        let moved = match kind {
            Kind::Code => return Some(self.past_code(own, container, own_nodes, down).unwrap_or(Movement::Prohibited)),
            Kind::Items if self.language == "json" => self.past_json(own, container, own_nodes, down),
            Kind::Members => self.past_members(own, container, &contents, (first, last), down),
            Kind::Cases | Kind::Items => self.past_sibling(own, container, kind, &contents, (first, last), down),
        };
        Some(moved.map_or(Movement::Prohibited, Movement::Lines))
    }

    /// A line in the way that is blank goes first.
    fn blank_beside(&self, own: &Range<usize>, down: bool) -> Option<Range<usize>> {
        let line = if down { own.end } else { own.start.checked_sub(1)? };
        (line < self.line_count() && self.is_blank(line)).then(|| line..line + 1)
    }

    /// `calcInsertOffset`: the next line that statements can go before.
    fn past_code(&self, own: Range<usize>, container: Node<'a>, nodes: &[Node<'a>], down: bool) -> Option<Movement> {
        let from = home(container);
        let guard = |node: Node<'a>| {
            let guards = |node: &Node| {
                is_guard(*node) || is_closure(*node) && node.parent().is_some_and(|parent| parent.kind() == "variable_declarator")
            };
            parents(node).find(guards).map(|node| node.id())
        };
        let mut line = if down { own.end + 1 } else { own.start - 1 };
        let (to, before) = loop {
            if line > self.line_count() {
                return None;
            }
            match self.code_at(line) {
                Some(Place::In(to, before)) if guard(to) == guard(from) => break (to, before),
                Some(Place::Beside(branch)) if guard(branch) == guard(from) => {
                    let header = branch.prev_sibling().map_or(branch.start_byte(), |before| self.range(before).end);
                    return Some(Movement::Surround([(header, " {"), (self.end(self.lines(branch).end - 1), "}")]));
                }
                _ => {}
            }
            line = if down { line + 1 } else { line.checked_sub(1)? };
        };
        let mut moved = passes(own.clone(), if down { own.end..line } else { line..own.start });
        if to.id() != from.id() {
            moved.indent = Some(self.indent_in(to, before, nodes));
        }
        Some(Movement::Lines(moved))
    }

    /// The indentation of what goes into a container before `before`.
    fn indent_in(&self, to: Node<'a>, before: Option<Node<'a>>, moved: &[Node<'a>]) -> Indent {
        // Labels and the preprocessor's lines have their own.
        let is_usual = |node: &Node| !node.kind().starts_with("preproc") && node.kind() != "labeled_statement";
        let statements: Vec<_> = self.statements(to).into_iter().filter(is_usual).collect();
        let before = before.filter(is_usual);
        let before = before.or_else(|| statements.iter().rev().find(|node| !moved.iter().any(|moved| moved.id() == node.id())).copied());
        let line = before.map(|node| self.lines(node).start);
        let starts_line =
            |line: &usize| before.is_some_and(|node| self.first(self.start(*line)..self.start(*line + 1)) == Some(node.start_byte()));
        line.filter(starts_line).map_or(Indent::Deeper(self.lines(to).start), Indent::Like)
    }

    /// Where a statement before a line would be.
    fn code_at(&self, line: usize) -> Option<Place<'a>> {
        let start = self.start(line);
        let is_code = |node: Node| self.kind(node) == Some(Kind::Code);
        let Some(byte) = self.first(start..self.rope.len_bytes()) else { return is_code(self.root).then_some(Place::In(self.root, None)) };
        if start < self.rope.len_bytes()
            && let Some(leaf) = self.leaf(start)
            && literal(leaf).is_some()
            && self.range(leaf).start < start
            && start < self.range(leaf).end
        {
            return None;
        }
        let leaf = self.leaf(byte)?;
        let parent = leaf.parent()?;
        if leaf.kind() == "}" {
            let last_case = || self.contents(parent).last().copied();
            let block = if self.kind(parent) == Some(Kind::Cases) { last_case()? } else { parent };
            return is_code(block).then_some(Place::In(block, None));
        }
        for node in parents(leaf).take_while(|node| node.start_byte() == leaf.start_byte()) {
            let parent = node.parent()?;
            let kind = self.kind(parent);
            let branches = [
                "if_statement",
                "else_clause",
                "while_statement",
                "do_statement",
                "for_statement",
                "enhanced_for_statement",
                "for_in_statement",
            ];
            if branches.contains(&parent.kind()) && node.is_named() && !is_comment(node) && !is_block(node) {
                // `statementCanBePlacedAlong`.
                let is_branch = parent.kind() == "else_clause"
                    || ["consequence", "alternative", "body"].iter().any(|field| parent.child_by_field_name(field) == Some(node));
                return (is_branch && self.owns_lines((node, node))).then_some(Place::Beside(node));
            }
            let contents = kind.map_or(Vec::new(), |_| self.contents(parent));
            let Some(index) = contents.iter().position(|child| child.id() == node.id()) else { continue };
            let before = index.checked_sub(1).map(|index| contents[index]);
            if kind == Some(Kind::Cases) {
                // The end of the case before.
                return before.filter(|case| is_code(*case)).map(|case| Place::In(case, None));
            }
            if kind != Some(Kind::Code) {
                return None;
            }
            let attached = before.is_some_and(|before| self.is_attached(before, Kind::Code) && self.near(before, node));
            return (!attached).then(|| Place::In(home(parent), Some(node)));
        }
        None
    }

    /// `itIsTheClosingCurlyBraceWeAreMoving` and `checkForMovableClosingBrace`: a block takes in the statement after it or
    /// leaves out its last one.
    fn closing_brace(&self, lines: &Range<usize>, down: bool) -> Option<Movement> {
        let brace = lines.start;
        if lines.len() != 1 || self.text(self.start(brace)..self.end(brace)).trim() != "}" {
            return None;
        }
        let block = self.leaf(self.first(self.start(brace)..self.end(brace))?)?.parent().filter(|node| is_block(*node))?;
        let mut statement = block;
        let list = loop {
            let parent = statement.parent()?;
            if is_guard(statement) || is_closure(statement) || is_branch(statement) || statement.kind() == "match_arm" {
                return None;
            }
            if self.kind(parent) == Some(Kind::Code) && self.contents(parent).iter().any(|child| child.id() == statement.id()) {
                break parent;
            }
            statement = parent;
        };
        if self.range(statement).end != self.range(block).end {
            // More of the statement follows, such as an `else`.
            return Some(Movement::Prohibited);
        }
        let inside = self.statements(block);
        let passed = if down {
            let contents = self.contents(list);
            let index = contents.iter().position(|child| child.id() == statement.id())?;
            contents.get(index + 1).map(|node| {
                let (first, last) = self.unit(&contents, index + 1, index + 1, Kind::Code);
                debug_assert_eq!(contents[first].id(), node.id());
                (contents[first], contents[last])
            })
        } else {
            let last = inside.len().checked_sub(1);
            last.map(|last| self.unit(&inside, last, last, Kind::Code)).map(|(first, last)| (inside[first], inside[last]))
        };
        let Some(passed) = passed.filter(|passed| self.owns_lines(*passed)) else { return Some(Movement::Prohibited) };
        let mut moved = passes(lines.clone(), self.lines_of(passed));
        moved.other_indent = Some(if down { self.indent_in(block, None, &[]) } else { Indent::Like(brace) });
        Some(Movement::Lines(moved))
    }

    /// The branches of a `switch` and what is in brackets stay in them (`getWhenEntryTargetRange`, `isForbiddenMove`).
    fn past_sibling(
        &self,
        own: Range<usize>,
        container: Node<'a>,
        kind: Kind,
        contents: &[Node<'a>],
        (first, last): (usize, usize),
        down: bool,
    ) -> Option<Moved> {
        let index = if down { last + 1 } else { first.checked_sub(1)? };
        let next = contents.get(index)?;
        if let Some(blank) = self.blank_beside(&own, down) {
            return Some(passes(own, blank));
        }
        // These have their places.
        let fixed = ["base_field_initializer", "remaining_field_pattern", "self_parameter", "enum_body_declarations"];
        let (from, to) = self.passed(contents, index, (first, last), kind);
        let nodes = (contents[from], contents[to]);
        if fixed.contains(&next.kind()) || contents[first..=last].iter().any(|node| fixed.contains(&node.kind())) || !self.owns_lines(nodes)
        {
            return None;
        }
        let mut moved = passes(own, self.lines_of(nodes));
        if kind == Kind::Items {
            let mut order: Vec<_> = contents.to_vec();
            if down {
                order[first..=to].rotate_left(last + 1 - first)
            } else {
                order[from..=last].rotate_left(first - from)
            }
            moved.edits = self.separated(container, contents, &order);
        }
        Some(moved)
    }

    /// `addCommaIfNeeded` and `trimCommaIfNeeded`: the commas of a container's elements in a new order.
    fn separated(&self, container: Node<'a>, before: &[Node<'a>], after: &[Node<'a>]) -> Vec<(Range<usize>, &'static str)> {
        let is_item = |node: &&Node<'a>| !is_comment(**node) && !is_attribute(**node) && node.kind() != "enum_body_declarations";
        // A comma is in the element or after it.
        let comma = |node: Node<'a>| {
            let own = children(node).last().copied().filter(|last| last.kind() == ",");
            let next = std::iter::successors(node.next_sibling(), |node| node.next_sibling()).find(|next| !is_comment(*next));
            own.or_else(|| next.filter(|next| next.kind() == ",")).map(|comma| comma.byte_range())
        };
        let is_free = |node: Node<'a>| node.kind() == "match_arm" && node.child_by_field_name("value").is_some_and(is_block);
        let old: Vec<_> = before.iter().filter(is_item).copied().collect();
        if self.language != "json" && !old.iter().any(|node| comma(*node).is_some()) {
            return Vec::new();
        }
        let trailing = old.last().is_some_and(|last| comma(*last).is_some());
        let items: Vec<_> = after.iter().filter(is_item).copied().collect();
        let mut edits = Vec::new();
        for (index, node) in items.iter().enumerate().filter(|(_, node)| !is_free(**node)) {
            let wanted = index + 1 < items.len() || trailing;
            match comma(*node) {
                // The last arm of a `match` may always have one.
                Some(comma) if !wanted && node.kind() != "match_arm" => edits.push((comma, "")),
                None if wanted => edits.push((self.range(*node).end..self.range(*node).end, ",")),
                _ => {}
            }
        }
        // A semicolon after the last constant of an enum with members.
        if let Some(semicolon) = child(container, &["enum_body_declarations"]).and_then(|members| child(members, &[";"]))
            && let (Some(old), Some(new)) = (old.last(), items.last())
            && old.id() != new.id()
            && self.lines(semicolon).start + 1 == self.lines(*old).end
        {
            let end = self.range(*new).end;
            edits.extend([(semicolon.byte_range(), ""), (end..end, ";")]);
        }
        edits.sort_by_key(|(range, _)| (range.start, range.end));
        edits
    }

    /// `JsonLineMover`: properties and elements go in and out of what is around them.
    fn past_json(&self, own: Range<usize>, from: Node<'a>, nodes: &[Node<'a>], down: bool) -> Option<Moved> {
        if let Some(blank) = self.blank_beside(&own, down) {
            return Some(passes(own, blank));
        }
        let mut line = if down { own.end + 1 } else { own.start - 1 };
        let is_pair = nodes.iter().any(|node| node.kind() == "pair");
        let is_value = nodes.iter().any(|node| !is_comment(*node) && node.kind() != "pair");
        let (to, before) = loop {
            if line >= self.line_count() {
                return None;
            }
            let found = self.first(self.start(line)..self.end(line)).and_then(|byte| self.leaf(byte)).and_then(|leaf| {
                let parent = leaf.parent()?;
                if matches!(leaf.kind(), "}" | "]") {
                    return Some((parent, None));
                }
                let starts = parents(leaf).take_while(|node| node.start_byte() == leaf.start_byte());
                let element = starts.into_iter().find(|node| node.parent().is_some_and(|parent| self.kind(parent) == Some(Kind::Items)))?;
                Some((element.parent()?, Some(element)))
            });
            // Not a property among values, or the other way round.
            let fits = |to: Node| !(is_pair && to.kind() == "array" || is_value && to.kind() == "object");
            if let Some(found) = found.filter(|(to, _)| fits(*to)) {
                break found;
            }
            line = if down { line + 1 } else { line.checked_sub(1)? };
        };
        let mut moved = passes(own.clone(), if down { own.end..line } else { line..own.start });
        let is_own = |node: &Node| nodes.iter().any(|own| own.id() == node.id());
        let old = self.contents(to);
        let mut new: Vec<_> = old.iter().filter(|node| !is_own(node)).copied().collect();
        let at = before.and_then(|before| new.iter().position(|node| node.id() == before.id())).unwrap_or(new.len());
        new.splice(at..at, nodes.iter().copied());
        moved.edits = self.separated(to, &old, &new);
        if to.id() != from.id() {
            moved.indent = Some(self.indent_in(to, before, nodes));
            let old = self.contents(from);
            let rest: Vec<_> = old.iter().filter(|node| !is_own(node)).copied().collect();
            let edits = self.separated(from, &old, &rest);
            // What both give the moved ones is the same place.
            moved.edits.extend(edits);
            moved.edits.sort_by_key(|(range, _)| (range.start, range.end));
            moved.edits.dedup();
        }
        Some(moved)
    }

    /// The body of a class or the like.
    fn body(&self, node: Node<'a>) -> Option<Node<'a>> {
        let own = if node.kind() == "export_statement" { children(node).into_iter().find(|child| is_guard(*child))? } else { node };
        let body = own.child_by_field_name("body")?;
        let body = child(body, &["enum_body_declarations"]).unwrap_or(body);
        (self.kind(body) == Some(Kind::Members)).then_some(body)
    }

    /// What members are between: braces, or an enum's semicolon and brace.
    fn frame(&self, body: Node<'a>) -> Option<(Node<'a>, Node<'a>)> {
        if body.kind() == "enum_body_declarations" {
            return child(body, &[";"]).zip(brackets(body.parent()?).map(|(_, close)| close));
        }
        brackets(body)
    }

    /// Whether a declaration may be in another container than its own.
    fn fits(&self, node: Node<'a>, to: Node<'a>) -> bool {
        let owner = to.parent();
        let class_like = self.body(node).is_some() || node.kind().starts_with("enum_");
        match self.language {
            _ if is_comment(node) || is_attribute(node) => true,
            "rust" => {
                let type_body = owner.is_some_and(|owner| matches!(owner.kind(), "impl_item" | "trait_item" | "foreign_mod_item"));
                let takes_self = node.child_by_field_name("parameters").is_some_and(|list| child(list, &["self_parameter"]).is_some());
                let members =
                    ["function_item", "function_signature_item", "const_item", "type_item", "associated_type", "macro_invocation"];
                if type_body { members.contains(&node.kind()) } else { !takes_self && node.kind() != "associated_type" }
            }
            "java" | "c_sharp" => class_like || owner.is_some_and(|owner| !owner.kind().contains("namespace") && to.kind() != "enum_body"),
            "cpp" => to.kind() != "field_declaration_list",
            _ => false,
        }
    }

    /// `JavaDeclarationMover` and `KotlinDeclarationMover`.
    fn past_members(
        &self,
        own: Range<usize>,
        container: Node<'a>,
        contents: &[Node<'a>],
        (first, last): (usize, usize),
        down: bool,
    ) -> Option<Moved> {
        let nodes = &contents[first..=last];
        let index = if down { Some(last + 1) } else { first.checked_sub(1) };
        let next = index.and_then(|index| contents.get(index).map(|node| (index, *node)));
        if let Some(blank) = self.blank_beside(&own, down) {
            // `emptyLineCanBeDeletedAccordingToCodeStyle`.
            let blanks = if down {
                (own.end..self.line_count()).take_while(|line| self.is_blank(*line)).count()
            } else {
                (0..own.start).rev().take_while(|line| self.is_blank(*line)).count()
            };
            let tall = own.len() > 1 || next.is_some_and(|(_, next)| self.lines(next).len() > 1);
            if blanks > usize::from(tall && next.is_some()) {
                return Some(passes(own, blank));
            }
        }
        let Some((index, next)) = next else {
            // Out of the class.
            let class = parents(container).skip(1).find(|node| node.kind() != "enum_body_declarations" && node.kind() != "enum_body")?;
            // Not a class in code.
            class.parent().filter(|parent| self.kind(*parent) == Some(Kind::Members))?;
            let around = class.parent()?;
            if self.kind(container) != Some(Kind::Members) || !nodes.iter().all(|node| self.fits(*node, around)) {
                return None;
            }
            let siblings = self.contents(around);
            let at = siblings.iter().position(|node| node.id() == class.id())?;
            let (from, _) = self.unit(&siblings, at, at, Kind::Members);
            let (open, close) = self.frame(container)?;
            let other = if down { self.lines(close) } else { self.lines(siblings[from]).start..self.lines(open).end };
            let between = if own.len() > 1 { Between::Blank } else { Between::Stays };
            let clear = if down { own.end <= other.start } else { other.end <= own.start };
            return clear.then(|| Moved { indent: Some(Indent::Like(self.lines(class).start)), between, ..passes(own, other) });
        };
        let (from, to) = self.passed(contents, index, (first, last), Kind::Members);
        let unit = (contents[from], contents[to]);
        let next = if down { unit.1 } else { next };
        if nodes.iter().any(|node| is_import(*node)) != is_import(next) && !is_comment(next) {
            return None;
        }
        if !self.owns_lines(unit) {
            return None;
        }
        // Into the class, if it is on lines of its own.
        if let Some(body) = self.body(unit.1)
            && let Some((open, close)) = self.frame(body)
            && self.lines(open).end <= self.lines(close).start
            && nodes.iter().all(|node| self.fits(*node, body))
        {
            let members = self.contents(body);
            let beside = if down { members.first() } else { members.last() };
            let indent = beside.map_or(Indent::Deeper(self.lines(unit.1).start), |node| Indent::Like(self.lines(*node).start));
            let other = if down { self.lines(unit.0).start..self.lines(open).end } else { self.lines(close) };
            return Some(Moved { indent: Some(indent), between: Between::Goes, ..passes(own, other) });
        }
        Some(passes(own, self.lines_of(unit)))
    }
}

impl Syntax {
    /// Where Move Statement moves `lines`; none if there is no statement, so that it moves just them.
    /// `selection` is the bytes selected, if any are.
    pub fn statement_movement(&self, rope: &Rope, lines: Range<usize>, selection: Option<Range<usize>>, down: bool) -> Option<Movement> {
        let tree = self.tree()?;
        let text = Text { rope, root: tree.root_node(), language: self.language().name };
        if text.root.end_byte() > rope.len_bytes() {
            return None;
        }
        match text.language {
            "python" => text.python(lines, down),
            "yaml" => text.yaml(lines, down),
            language if LANGUAGES.contains(&language) => text.movement(lines, selection, down),
            _ => None,
        }
    }
}
