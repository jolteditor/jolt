//! How far the lines of code go in, by the syntax tree: for Auto-Indent Lines, in place of IntelliJ's formatting models.

use ropey::Rope;
use tree_sitter::Node;

use crate::Syntax;
use crate::typing::{Literal, is_interpolation, literal};

/// What a line's indentation goes by. Places are bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineIndent {
    /// It starts in the first column.
    None,
    /// That many levels more than the line with a place, and then some spaces.
    From { place: usize, levels: usize, spaces: usize },
    /// Below that place.
    Below(usize),
    /// The code around it is broken.
    Unknown,
}

/// Containers that only group what is in them.
const GROUPS: &[&str] = &["statement_list", "enum_body_declarations", "body_statement", "then", "do", "block_body"];
/// What goes on with a statement at the statement's own indentation.
const CLAUSES: &[&str] = &[
    "else",
    "else_clause",
    "else_if_clause",
    "elseif_clause",
    "elsif",
    "elif_clause",
    "catch_clause",
    "catch",
    "finally_clause",
    "finally",
    "where_clause",
    "where",
    "rescue",
    "ensure",
    "when",
    "while",
    "end",
    "fi",
    "done",
    "esac",
    "then",
    "do",
    "end_tag",
    "jsx_closing_element",
    ">",
    "/>",
    "access_specifier",
];

fn closer_of(bracket: &str) -> Option<&'static str> {
    match bracket {
        "{" => Some("}"),
        "(" => Some(")"),
        "[" => Some("]"),
        "<" => Some(">"),
        "#[" => Some("]"),
        "${" => Some("}"),
        _ => None,
    }
}

/// The bracket in a node that is open before its child that starts at `at`.
fn opener<'t>(parent: Node<'t>, at: usize) -> Option<Node<'t>> {
    let mut open: Vec<Node> = Vec::new();
    let mut cursor = parent.walk();
    for child in parent.children(&mut cursor) {
        if child.start_byte() >= at {
            break;
        }
        // A sign between two values is no bracket.
        let is_bracket = child.kind() != "<" || parent.kind().contains("type") || parent.kind().contains("template");
        if is_bracket && closer_of(child.kind()).is_some() {
            open.push(child);
        } else if open.last().is_some_and(|open| closer_of(open.kind()) == Some(child.kind())) {
            open.pop();
        }
    }
    open.pop()
}

/// A label of a `switch` with what is done then.
fn is_case(node: Node) -> bool {
    matches!(
        node.kind(),
        "switch_block_statement_group"
            | "switch_case"
            | "switch_default"
            | "case_statement"
            | "default_statement"
            | "switch_section"
            | "expression_case"
            | "default_case"
            | "type_case"
            | "communication_case"
            | "case_item"
    )
}

/// Whether all that a node has before `at` are annotations and comments, or a head that stands on lines of its own.
fn has_only_annotations(node: Node, at: usize) -> bool {
    let mut cursor = node.walk();
    let mut before = node.children(&mut cursor).take_while(|child| child.start_byte() < at).peekable();
    if before.peek().is_none() {
        return false;
    }
    let is_apart = |child: Node| {
        let kind = child.kind();
        literal(child) == Some(Literal::Comment)
            || kind.contains("annotation")
            || kind.contains("attribute")
            || kind.contains("decorator")
            || kind == "template_parameter_list"
            || kind == "template"
    };
    let ends_before = |child: Node| child.end_byte() <= at;
    before.all(|child| {
        ends_before(child) && is_apart(child)
            || child.kind() == "modifiers" && {
                let mut cursor = child.walk();
                child.children(&mut cursor).take_while(|child| child.start_byte() < at).all(is_apart)
            }
    })
}

/// The place after a row's blanks.
fn first_of(rope: &Rope, row: usize) -> usize {
    let start = rope.line_to_byte(row);
    start + rope.bytes_at(start).take_while(|byte| matches!(byte, b' ' | b'\t')).count()
}

fn starts_row(rope: &Rope, at: usize) -> bool {
    rope.line_to_byte(rope.byte_to_line(at)) == at
}

/// Whether only blanks are before a place in its line.
fn starts_line(rope: &Rope, at: usize) -> bool {
    first_of(rope, rope.byte_to_line(at)) == at
}

/// Whether a node is what a condition leads to, without braces.
fn is_bare_body(parent: Node, node: Node) -> bool {
    let kind = parent.kind();
    let is_control = ["if_statement", "for_statement", "while_statement", "do_statement", "else_clause", "foreach_statement"]
        .contains(&kind)
        || matches!(kind, "enhanced_for_statement" | "for_in_statement" | "for_range_loop" | "using_statement" | "lock_statement");
    is_control
        && node.is_named()
        && (kind == "else_clause"
            || ["body", "consequence", "alternative"].iter().any(|field| parent.child_by_field_name(field) == Some(node)))
}

impl Syntax {
    /// What the indentation of a line goes by whose first character that isn't blank is at the byte `at`; none if that is to be
    /// kept: a comment in the first column if `keeps_comments`, a line of a string, or where the indentation itself says what a line is in.
    pub fn line_indent(&self, rope: &Rope, at: usize, keeps_comments: bool, continuation: Option<usize>) -> Option<LineIndent> {
        let tree = self.tree()?;
        let language = self.language();
        let (mut typing, name) = (language.typing(), language.name);
        typing.continuation = continuation.unwrap_or(typing.continuation);
        if matches!(name, "yaml" | "markdown" | "markdown_inline") {
            return None;
        }
        let mut node = tree.root_node().descendant_for_byte_range(at, at + 1)?;
        let mut outer = Some(node);
        while let Some(around) = outer.filter(|around| around.start_byte() < at) {
            match literal(around) {
                Some(Literal::Comment) => {
                    let starred = typing.doc_comments && rope.get_byte(at) == Some(b'*');
                    let row = rope.byte_to_line(at) - 1;
                    let before = first_of(rope, row);
                    // Not only its end.
                    let all = before == around.start_byte() || rope.get_byte(before) == Some(b'*');
                    return starred.then_some(LineIndent::From { place: around.start_byte(), levels: 0, spaces: usize::from(all) });
                }
                _ if is_interpolation(around) => break,
                Some(Literal::String) => return None,
                _ => outer = around.parent(),
            }
        }
        if node.start_byte() < at {
            // Text goes on.
            let element = node.parent().filter(|_| matches!(node.kind(), "text" | "jsx_text"))?;
            let around = std::iter::successors(Some(element), |element| element.parent());
            for element in around.filter(|element| element.kind() == "element") {
                self.levels_in_element(rope, element)?;
            }
            return match self.levels_in_element(rope, element)? {
                0 if element.parent().is_none() => Some(LineIndent::None),
                levels => Some(LineIndent::From { place: element.start_byte(), levels, spaces: 0 }),
            };
        }
        let leaf = node.kind();
        if leaf.starts_with('#') && matches!(name, "c" | "cpp" | "c_sharp") {
            return Some(LineIndent::None);
        }
        // `KEEP_FIRST_COLUMN_COMMENT`, where comments are made of lines there.
        let is_plain = literal(node) == Some(Literal::Comment)
            && node.start_position().row == node.end_position().row
            && rope.get_byte_slice(at..at + 3).is_none_or(|start| start != "/**");
        if keeps_comments && !typing.comment_indented && is_plain && rope.byte_to_line(at) > 0 && starts_row(rope, at) {
            return None;
        }
        let has_outer_labels = matches!(name, "go" | "c" | "cpp");
        let from = |place: usize, levels: usize| Some(LineIndent::From { place, levels, spaces: 0 });
        // The kind of the node in a container that only groups.
        let mut grouped = None;
        loop {
            let Some(parent) = node.parent() else { return Some(LineIndent::None) };
            if parent.start_byte() == node.start_byte() && parent.parent().is_some() {
                grouped = GROUPS.contains(&parent.kind()).then_some(node.kind());
                node = parent;
                continue;
            }
            if parent.is_error() {
                return Some(LineIndent::Unknown);
            }
            let place = node.start_byte().max(at);
            if parent.parent().is_none() {
                return (!typing.colon_blocks).then_some(LineIndent::None);
            }
            let kind = grouped.unwrap_or(node.kind());
            let open = opener(parent, node.start_byte());
            if parent.kind() == "preproc_def" || parent.kind() == "preproc_function_def" {
                return None;
            }
            if let Some(open) = open {
                let place = self.place_of(open, parent);
                if closer_of(open.kind()) == Some(kind) || kind == "access_specifier" {
                    return from(place, 0);
                }
                let is_label = is_case(node) && name == "go";
                let first = open.next_sibling().filter(|first| first.start_byte() < node.start_byte());
                let first = first.filter(|first| first.start_position().row == open.start_position().row);
                let declares = parent.kind().contains("param") && !parent.kind().contains("type");
                if let Some(first) = first.filter(|first| {
                    literal(*first) != Some(Literal::Comment)
                        && open.kind() != "{"
                        && (typing.colon_blocks
                            || matches!(name, "java" | "javascript" | "typescript" | "tsx") && parent.kind() == "for_statement"
                            || declares && matches!(name, "java" | "javascript" | "typescript" | "tsx" | "php" | "c_sharp"))
                }) {
                    return Some(LineIndent::Below(first.start_byte()));
                }
                let deep = open.kind() == "(" || declares && typing.colon_blocks;
                let levels = match open.kind() {
                    _ if is_label || kind == "labeled_statement" && has_outer_labels => 0,
                    _ if typing.colon_blocks && declares => 2,
                    _ if deep || name == "java" && parent.kind() == "array_initializer" => typing.continuation,
                    _ => 1,
                };
                return from(place, levels);
            }
            if typing.colon_blocks {
                return None;
            }
            if GROUPS.contains(&parent.kind()) || parent.kind().starts_with("preproc_") || has_only_annotations(parent, place) {
                grouped = GROUPS.contains(&parent.kind()).then_some(kind);
                node = parent;
                continue;
            }
            let start = parent.start_byte();
            if matches!(parent.kind(), "element" | "jsx_element" | "jsx_fragment") && !CLAUSES.contains(&kind) {
                return from(start, self.levels_in_element(rope, parent)?);
            }
            if CLAUSES.contains(&kind) || kind != "jsx_expression" && node.child(0).is_some_and(|first| first.kind() == "{") {
                return from(start, 0);
            }
            if is_case(parent) {
                return from(start, usize::from(!kind.contains("label")));
            }
            // The name after a type, or what a chain of values starts.
            let is_named = parent.child_by_field_name("name").or_else(|| parent.child_by_field_name("declarator"));
            let is_head = (parent.kind().contains("declaration") || parent.kind().contains("definition"))
                && is_named.is_some_and(|name| node.start_byte() <= name.start_byte());
            let goes_on = matches!(parent.kind(), "or_pattern" | "selectors" | "table" | "table_array_element")
                || kind == ";"
                || parent.kind() == "labeled_statement" && !has_outer_labels
                || parent.kind() == "binary_expression" && !matches!(name, "rust" | "go") && starts_line(rope, start);
            if is_head || goes_on {
                return from(start, 0);
            }
            // rustfmt: `})` and below it `.b()`.
            if name == "rust" && rope.get_byte(place) == Some(b'.') {
                let rows = (0..rope.byte_to_line(place)).rev().map(|row| first_of(rope, row));
                let before = rows.map(|at| (at, rope.get_byte(at))).find(|(_, byte)| !matches!(byte, None | Some(b'\n' | b'\r')));
                if let Some((before, _)) = before.filter(|(at, byte)| matches!(byte, Some(b')' | b']' | b'}')) && *at >= start) {
                    return from(before, 0);
                }
            }
            if is_bare_body(parent, node) || parent.kind() == "where_clause" {
                return from(start, 1);
            }
            // `CONTINUATION_INDENT_SIZE` of HTML.
            return from(start, if name == "html" { 2 } else { typing.continuation });
        }
    }

    /// How far what an element contains goes in; none if that is to be kept (`HtmlPolicy`, `HTML_DO_NOT_INDENT_CHILDREN_OF`).
    fn levels_in_element(&self, rope: &Rope, element: Node) -> Option<usize> {
        let name = element.child(0).and_then(|tag| tag.children(&mut tag.walk()).find(|child| child.kind() == "tag_name"));
        let name = name.map(|name| rope.byte_slice(name.byte_range()).to_string().to_lowercase()).unwrap_or_default();
        match name.as_str() {
            "pre" | "textarea" => None,
            "html" | "body" | "thead" | "tbody" | "tfoot" if self.language().name == "html" => Some(0),
            _ => Some(1),
        }
    }

    /// The place whose line says how far a bracket's contents go in.
    fn place_of(&self, open: Node, node: Node) -> usize {
        let Some(owner) = node.parent().filter(|_| open.kind() == "{") else { return open.start_byte() };
        let is_code = !["argument", "call", "token_tree", "list", "array", "block", "source", "program", "unit", "body"]
            .iter()
            .any(|name| owner.kind().contains(name));
        let node = if node.child(0) == Some(open) { owner } else { node };
        if is_code || node != owner { node.start_byte() } else { open.start_byte() }
    }
}
