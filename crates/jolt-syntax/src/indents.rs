//! How far the lines of code go in, by the syntax tree: for Auto-Indent Lines, in place of IntelliJ's formatting models.

use ropey::Rope;
use tree_sitter::Node;

use crate::Syntax;
use crate::markup::{self, Tag, VOID_ELEMENTS};
use crate::typing::{Literal, is_interpolation, literal};

/// What a line's indentation goes by. Places are bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineIndent {
    /// It starts in the first column.
    None,
    /// That much more than the line with a place, and then some spaces.
    From { place: usize, depth: Depth, spaces: usize },
    /// Below that place.
    Below(usize),
    /// The code around it is broken.
    Unknown,
}

/// How much a line goes in from another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Depth {
    Levels(usize),
    /// As what goes on with a line does (`CONTINUATION_INDENT_SIZE`).
    Continued,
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
    "ETag",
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
    pub fn line_indent(&self, rope: &Rope, at: usize, keeps_comments: bool) -> Option<LineIndent> {
        let tree = self.tree()?;
        let language = self.language();
        let (typing, name) = (language.typing(), language.name);
        if matches!(name, "yaml" | "markdown" | "markdown_inline") {
            return None;
        }
        let mut node = tree.root_node().descendant_for_byte_range(at, at + 1)?;
        let mut outer = Some(node);
        while let Some(around) = outer.filter(|around| around.start_byte() < at) {
            match literal(around) {
                Some(Literal::Comment) => {
                    let starred = typing.doc_comments && rope.get_byte(at) == Some(b'*');
                    let row = rope.byte_to_line(at).checked_sub(1)?;
                    let before = first_of(rope, row);
                    // Not only its end.
                    let all = before == around.start_byte() || rope.get_byte(before) == Some(b'*');
                    return starred.then_some(LineIndent::From {
                        place: around.start_byte(),
                        depth: Depth::Levels(0),
                        spaces: usize::from(all),
                    });
                }
                _ if is_interpolation(around) => break,
                Some(Literal::String) => return None,
                _ => outer = around.parent(),
            }
        }
        // `CDATA` stays as it is.
        if std::iter::successors(Some(node), |node| node.parent()).any(|node| node.kind() == "CDSect" && node.start_byte() < at) {
            return None;
        }
        if node.start_byte() < at {
            // Text goes on.
            let parent = node.parent().filter(|_| markup::is_text(node))?;
            let element = markup::element_around(node).unwrap_or(parent);
            let around = std::iter::successors(Some(element), |element| element.parent());
            for element in around.filter(|element| element.kind() == "element") {
                self.levels_in_element(rope, element)?;
            }
            return match self.levels_in_element(rope, element)? {
                0 if element.parent().is_none() => Some(LineIndent::None),
                levels => Some(LineIndent::From { place: element.start_byte(), depth: Depth::Levels(levels), spaces: 0 }),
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
        if keeps_comments
            && !typing.comment_indented
            && !language.is_markup()
            && is_plain
            && rope.byte_to_line(at) > 0
            && starts_row(rope, at)
        {
            return None;
        }
        let has_outer_labels = matches!(name, "go" | "c" | "cpp");
        let from = |place: usize, levels: usize| Some(LineIndent::From { place, depth: Depth::Levels(levels), spaces: 0 });
        let continued = |place: usize| Some(LineIndent::From { place, depth: Depth::Continued, spaces: 0 });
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
                let deep = open.kind() == "(" || open.kind() == "<" && name == "java" || declares && typing.colon_blocks;
                return match open.kind() {
                    _ if is_label || kind == "labeled_statement" && has_outer_labels => from(place, 0),
                    _ if typing.colon_blocks && declares => from(place, 2),
                    _ if deep || name == "java" && parent.kind() == "array_initializer" => continued(place),
                    _ => from(place, 1),
                };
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
            if let Some(element) = markup::element_around(node).filter(|_| !CLAUSES.contains(&kind) && markup::tag(parent).is_none()) {
                return from(element.start_byte(), self.levels_in_element(rope, element)?);
            }
            let is_block =
                !matches!(kind, "jsx_expression" | "array_initializer") && node.child(0).is_some_and(|first| first.kind() == "{");
            if CLAUSES.contains(&kind) || is_block {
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
            // `HTML_ALIGN_ATTRIBUTES` and `XML_ALIGN_ATTRIBUTES`.
            if language.is_markup() && markup::is_attribute(node) {
                let first = parent.children(&mut parent.walk()).find(|child| markup::is_attribute(*child) && child.end_byte() <= place);
                if let Some(first) = first {
                    return Some(LineIndent::Below(first.start_byte()));
                }
            }
            // `CONTINUATION_INDENT_SIZE` of HTML and XML.
            return if language.is_markup() { from(start, 2) } else { continued(start) };
        }
    }

    /// What a new line at a byte goes by between the tags of an element or in a tag; none in code, in fixed text and outside of all.
    pub fn line_indent_in_markup(&self, rope: &Rope, at: usize) -> Option<LineIndent> {
        let node = self.tree()?.root_node().descendant_for_byte_range(at.checked_sub(1)?, at)?;
        let language = self.language();
        let is_void = |name: &str| language.name == "html" && VOID_ELEMENTS.contains(&name.to_lowercase().as_str());
        for node in std::iter::successors(Some(node), |node| node.parent()) {
            let place = node.start_byte();
            let tag = markup::tag(node);
            match node.kind() {
                "raw_text" | "comment" | "Comment" | "CDSect" | "PI" | "doctypedecl" | "jsx_expression" if at < node.end_byte() => {
                    return None;
                }
                _ if tag == Some(Tag::End) && at < node.end_byte() => return None,
                _ if tag.is_some() && at < node.end_byte() => {
                    // `HTML_ALIGN_ATTRIBUTES` and `XML_ALIGN_ATTRIBUTES`.
                    let first = node.children(&mut node.walk()).find(|child| markup::is_attribute(*child) && child.end_byte() <= at);
                    let first = first.filter(|_| language.is_markup());
                    let deeper = LineIndent::From { place, depth: Depth::Levels(if language.is_markup() { 2 } else { 1 }), spaces: 0 };
                    return Some(first.map_or(deeper, |first| LineIndent::Below(first.start_byte())));
                }
                // One that isn't closed, at the end.
                _ if tag == Some(Tag::Start) && node.parent().is_some_and(|parent| parent.is_error()) => {
                    let name = markup::name(node).map(|name| rope.byte_slice(name.byte_range()).to_string()).unwrap_or_default();
                    return (!is_void(&name)).then_some(LineIndent::From { place, depth: Depth::Levels(1), spaces: 0 });
                }
                _ if tag.is_none() && markup::is_element(node) => {
                    let starts_before = node.child(0).is_some_and(|open| open.end_byte() <= at);
                    let is_open = match markup::closing(node) {
                        Some(end) => at <= end.start_byte(),
                        None => markup::tag(node.child(0)?) != Some(Tag::Empty) && !is_void(&markup::element_name(rope, node)),
                    };
                    if starts_before && is_open {
                        let levels = self.levels_in_element(rope, node).unwrap_or(1);
                        return Some(LineIndent::From { place, depth: Depth::Levels(levels), spaces: 0 });
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// Whether a byte is in the text of a script or style.
    pub fn is_in_script(&self, at: usize) -> bool {
        let node = self.tree().and_then(|tree| tree.root_node().descendant_for_byte_range(at.saturating_sub(1), at));
        node.is_some_and(|node| node.kind() == "raw_text")
    }

    /// The start of the element without contents between whose two tags a byte is (`EnterBetweenXmlTagsHandler`).
    pub fn element_split_at(&self, at: usize) -> Option<usize> {
        let node = at.checked_sub(1).zip(self.tree()).and_then(|(before, tree)| tree.root_node().descendant_for_byte_range(before, at));
        let tag = std::iter::successors(node, |node| node.parent()).find(|node| markup::tag(*node) == Some(Tag::Start));
        let next = tag.filter(|tag| tag.end_byte() == at).and_then(|tag| tag.next_sibling());
        let next = next.filter(|next| markup::tag(*next) == Some(Tag::End) && next.start_byte() == at);
        next.and_then(|next| next.parent()).map(|element| element.start_byte())
    }

    /// What the bracket at a byte belongs to, by its grammar's name; none where the code is broken.
    pub fn owner_of(&self, at: usize) -> Option<&str> {
        let node = self.tree()?.root_node().descendant_for_byte_range(at, at + 1)?;
        node.parent().filter(|owner| !owner.is_error()).map(|owner| owner.kind())
    }

    /// How far what an element contains goes in; none if that is to be kept (`HtmlPolicy`, `HTML_DO_NOT_INDENT_CHILDREN_OF`).
    fn levels_in_element(&self, rope: &Rope, element: Node) -> Option<usize> {
        match markup::element_name(rope, element).as_str() {
            _ if self.language().name == "xml" => Some(1),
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
