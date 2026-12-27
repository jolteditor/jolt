// Copyright 2000-2023 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community, for syntax trees of any language:
// - java/java-frontback-impl/src/com/intellij/codeInsight/editorActions/wordSelection/FieldSelectioner.java
// - java/java-frontback-impl/src/com/intellij/codeInsight/editorActions/wordSelection/ForStatementHeaderSelectioner.java
// - java/java-frontback-impl/src/com/intellij/codeInsight/editorActions/wordSelection/IfStatementSelectioner.java
// - java/java-frontback-impl/src/com/intellij/codeInsight/editorActions/wordSelection/MethodCallSelectioner.java
// - java/java-frontback-impl/src/com/intellij/codeInsight/editorActions/wordSelection/ReferenceSelectioner.java
// - java/java-frontback-impl/src/com/intellij/codeInsight/editorActions/wordSelection/TypeCastSelectioner.java
// - xml/xml-common/src/com/intellij/codeInsight/editorActions/HtmlSelectioner.java
// - xml/xml-common/src/com/intellij/codeInsight/editorActions/XmlTagSelectioner.java
// - xml/xml-common/src/com/intellij/codeInsight/editorActions/XmlTokenSelectioner.java

//! The parts of a text that its syntax tree has around a place, as Extend Selection wants them. They stand for the PSI
//! elements that IntelliJ's selectioners ask, told apart by the names that the grammars have in common.

use std::ops::Range;
use std::sync::PoisonError;

use tree_sitter::{Node, Tree};

use crate::Syntax;
use crate::markup::{self, Tag, tag};
use crate::typing::{Literal, is_interpolation, literal};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElementKind {
    /// A bracket, separator, operator or word without a node of its own.
    Token,
    Comment,
    String,
    /// Arguments or parameters in their brackets.
    List,
    /// Something else in brackets: a block, a type's body, an array.
    Block,
    /// A function, a type or the like.
    Declaration,
    /// A field, a constant or another declaration outside of code.
    Field,
    /// Text between tags, whose `run` goes on over entities and white space.
    Text,
    Other,
}

/// Ranges are of bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Element {
    pub range: Range<usize>,
    pub kind: ElementKind,
    /// What is in its brackets; for text, itself where each part between white space is a token (HTML, not XML).
    pub inner: Option<Range<usize>>,
    /// It with the statements around it that no blank line separates.
    pub group: Option<Range<usize>>,
    /// Parts of it that belong together, such as a call's name and arguments.
    pub parts: Vec<Range<usize>>,
    /// Those that take the rest of their first or last line along, such as an `if` without its `else`.
    pub branches: Vec<Range<usize>>,
    /// A comment with those before and after it, or a declaration with the comments and attributes before it.
    pub run: Option<Range<usize>>,
}

/// Not the line break that some grammars have in a node.
pub(crate) fn range(node: Node, text: &impl Fn(usize) -> Option<u8>) -> Range<usize> {
    let mut range = node.byte_range();
    while range.end > range.start && text(range.end - 1).is_some_and(|byte| byte.is_ascii_whitespace()) {
        range.end -= 1;
    }
    range
}

/// A node's brackets. Those around types are none.
pub(crate) fn brackets(node: Node) -> Option<(Node, Node)> {
    let (first, last) = (node.child(0)?, node.child(node.child_count().checked_sub(1)? as u32)?);
    matches!((first.kind(), last.kind()), ("{", "}") | ("(", ")") | ("[", "]")).then_some((first, last))
}

/// What is between them.
fn inner(node: Node) -> Option<Range<usize>> {
    let (first, last) = brackets(node).filter(|_| node.child_count() > 2)?;
    Some(first.next_sibling()?.start_byte()..last.prev_sibling()?.end_byte())
}

/// One or more labels of a `switch` with the statements after them.
fn is_case(node: Node) -> bool {
    matches!(node.kind(), "switch_block_statement_group" | "switch_case" | "switch_default" | "case_statement" | "expression_case")
}

/// The first and the last statement of a case.
fn case_statements(node: Node) -> Option<(Node, Node)> {
    let mut cursor = node.walk();
    let colon = node.children(&mut cursor).filter(|child| child.kind() == ":").last()?;
    Some((colon.next_named_sibling()?, last(node)?))
}

/// Whether a node's children are statements.
pub(crate) fn has_statements(node: Node) -> bool {
    is_case(node)
        || ["block", "compound_statement", "statement_list", "body_statement", "constructor_body"]
            .iter()
            .any(|name| node.kind().contains(name))
}

pub(crate) fn child<'a>(node: Node<'a>, kinds: &[&str]) -> Option<Node<'a>> {
    let mut cursor = node.walk();
    node.children(&mut cursor).find(|child| kinds.contains(&child.kind()))
}

fn last(node: Node) -> Option<Node> {
    node.named_child(node.named_child_count().checked_sub(1)? as u32)
}

/// Where the `else` of an `if` starts, and its node, with or without the word.
fn alternative(node: Node) -> Option<(usize, Node)> {
    let node = node.child_by_field_name("alternative")?;
    let word = node.prev_sibling().filter(|word| word.kind() == "else").unwrap_or(node);
    Some((word.start_byte(), node))
}

/// `a.b` in `a.b()`: its own node in some grammars.
fn is_member(node: Node) -> bool {
    ["member", "field_expression", "attribute", "selector", "scoped_identifier"].iter().any(|name| node.kind().contains(name))
}

pub(crate) fn is_call(node: Node) -> bool {
    node.is_named() && (node.kind() == "call" || node.kind().contains("call_expression") || node.kind().contains("invocation"))
}

/// Nodes that IntelliJ's trees don't have.
fn is_extra(node: Node) -> bool {
    let Some(parent) = node.parent() else { return false };
    // An element's own tags, and in XML what is between them.
    if markup::is_element(parent) && !markup::is_element(node) && (tag(node).is_some() || node.kind() == "content") {
        return true;
    }
    let is = |field| parent.child_by_field_name(field) == Some(node);
    node.kind() == "variable_declarator" && parent.kind() == "local_variable_declaration"
        || node.kind() == "finally_clause"
        || node.kind() == "parenthesized_expression" && is("condition")
        || is_call(parent) && is_member(node) && is("function")
}

/// `ReferenceSelectioner`, `MethodCallSelectioner`, `FieldSelectioner` and `ForStatementHeaderSelectioner`.
fn parts(node: Node) -> Vec<Range<usize>> {
    let (start, end) = (node.start_byte(), node.end_byte());
    let field = |name| node.child_by_field_name(name);
    if is_call(node) && field("arguments").is_some() {
        let member = field("function").filter(|function| is_member(*function));
        let name = field("object").and(field("name")).or_else(|| last(member?));
        return name
            .map_or(Vec::new(), |name| vec![name.start_byte()..end, start..name.end_byte()])
            .into_iter()
            .chain([start..end])
            .collect();
    }
    if node.kind() == "finally" {
        // `FinallyBlockSelectioner`.
        return node.parent().map(|clause| clause.byte_range()).into_iter().collect();
    }
    if node.kind().starts_with("scoped_") {
        // The ends of a qualified name.
        let qualifiers =
            std::iter::successors(node.named_child(0), |node| node.kind().starts_with("scoped_").then(|| node.named_child(0))?);
        return qualifiers.filter(|node| node.kind().starts_with("scoped_")).filter_map(last).map(|name| name.start_byte()..end).collect();
    }
    if node.kind() == "field_declaration"
        && let (Some(kind), Some(name)) = (field("type"), field("declarator").and_then(|declarator| declarator.child_by_field_name("name")))
    {
        return vec![kind.start_byte()..name.end_byte()];
    }
    match (child(node, &["("]), child(node, &[")"])) {
        (Some(open), Some(close)) if node.kind().contains("for_") => vec![open.end_byte()..close.start_byte()],
        _ => Vec::new(),
    }
}

/// `IfStatementSelectioner`, `TypeCastSelectioner` and `CaseStatementsSelectioner`.
fn branches(node: Node, text: &impl Fn(usize) -> Option<u8>) -> Vec<Range<usize>> {
    if node.kind() == "switch_label" {
        let colon = node.next_sibling().filter(|colon| colon.kind() == ":");
        return colon.map(|colon| node.start_byte()..colon.end_byte()).into_iter().collect();
    }
    if is_case(node) {
        // Labels without statements go with the next ones.
        let (labels, _) = joined(node, |_, label| is_case(label) && case_statements(label).is_none(), |_, _| false);
        let (_, end) = joined(node, |_, _| false, |label, next| is_case(next) && case_statements(label).is_none());
        let statements = case_statements(end).map(|(first, last)| first.start_byte()..last.end_byte());
        return statements.into_iter().chain([labels.start_byte()..end.end_byte()]).collect();
    }
    if markup::is_element(node) {
        return of_tags(node, text);
    }
    if node.kind().contains("cast_expression") {
        let brackets = child(node, &["("]).zip(child(node, &[")"]));
        return brackets.map(|(open, close)| open.start_byte()..close.end_byte()).into_iter().collect();
    }
    if !matches!(node.kind(), "if_statement" | "if_expression") {
        return Vec::new();
    }
    let (Some(then), Some((from, other))) = (node.child_by_field_name("consequence"), alternative(node)) else { return Vec::new() };
    let mut ranges = vec![node.start_byte()..then.end_byte(), from..node.end_byte()];
    let nested = Some(other).filter(|other| other.kind() == node.kind()).or_else(|| child(other, &[node.kind()]));
    if let Some(nested) = nested.filter(|nested| alternative(*nested).is_some()) {
        ranges.extend(nested.child_by_field_name("consequence").map(|then| from..then.end_byte()));
    }
    ranges
}

/// `HtmlSelectioner.addTagSelection`: an element, what is between its tags, and its tags. In XML not the tags, but the element
/// with each comment before it (`XmlTagSelectioner`).
fn of_tags(node: Node, text: &impl Fn(usize) -> Option<u8>) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let (opening, closing) = (markup::opening(node), markup::closing(node));
    let opening = opening.filter(|opening| tag(*opening) == Some(Tag::Start));
    let between = opening.zip(closing).map(|(opening, closing)| opening.end_byte()..closing.start_byte());
    ranges.extend(between.filter(|between| !between.is_empty()));
    if node.child(0).is_none_or(|first| !matches!(first.kind(), "STag" | "EmptyElemTag")) {
        ranges.insert(0, range(node, text));
        ranges.extend([opening, closing].into_iter().flatten().map(|tag| tag.byte_range()));
        return ranges;
    }
    let is_blank = |node: Node| markup::is_text(node) && node.byte_range().all(|at| text(at).is_some_and(|c| c.is_ascii_whitespace()));
    let before = std::iter::successors(node.prev_sibling(), |node| node.prev_sibling());
    let comments = before.take_while(|node| is_comment(*node) || is_blank(*node)).filter(|node| is_comment(*node));
    ranges.extend(comments.map(|comment| comment.start_byte()..node.end_byte()));
    ranges
}

/// Text between tags with the entities and the white space in and around it, which IntelliJ's trees have as one element.
fn text_run(node: Node) -> Range<usize> {
    let goes_on = |node: &Node| markup::is_text(*node) || matches!(node.kind(), "entity" | "EntityRef" | "CharRef");
    let before = std::iter::successors(node.prev_sibling(), |node| node.prev_sibling()).find(|node| !goes_on(node));
    let after = std::iter::successors(node.next_sibling(), |node| node.next_sibling()).find(|node| !goes_on(node));
    let around = node.parent().map_or(node.byte_range(), |parent| parent.byte_range());
    before.map_or(around.start, |node| node.end_byte())..after.map_or(around.end, |node| node.start_byte())
}

pub(crate) fn is_comment(node: Node) -> bool {
    literal(node) == Some(Literal::Comment)
}

pub(crate) fn kind(node: Node) -> ElementKind {
    let name = node.kind();
    match literal(node) {
        Some(Literal::Comment) => return ElementKind::Comment,
        Some(Literal::String) => return ElementKind::String,
        None => {}
    }
    let has = |names: &[&str]| names.iter().any(|part| name.contains(part));
    let declares = name.ends_with("_item") || name.ends_with("_declaration") || name.ends_with("_definition");
    let types = ["function", "method", "class", "interface", "constructor", "struct", "enum", "trait", "impl_item", "mod_item", "module"];
    if !node.is_named() {
        ElementKind::Token
    } else if markup::is_text(node) {
        ElementKind::Text
    } else if brackets(node).is_some() {
        if has(&["argument", "parameter"]) { ElementKind::List } else { ElementKind::Block }
    } else if declares
        && !has(&["import", "package", "use_", "attribute"])
        && (has(&types) || node.parent().is_some_and(|parent| !has_statements(parent)))
    {
        if has(&types) { ElementKind::Declaration } else { ElementKind::Field }
    } else {
        ElementKind::Other
    }
}

/// No blank line between: from the text's end, as a comment's node may have its line break.
pub(crate) fn near(one: Node, other: Node, text: &impl Fn(usize) -> Option<u8>) -> bool {
    let (first, last) = if one.start_byte() < other.start_byte() { (one, other) } else { (other, one) };
    let gap = range(first, text).end..last.start_byte();
    gap.filter(|byte| text(*byte) == Some(b'\n')).count() < 2
}

pub(crate) fn is_attached(node: Node) -> bool {
    is_comment(node) || node.kind().contains("attribute_item")
}

/// The declaration that a comment or an attribute before it belongs to; in IntelliJ's trees it is around them.
fn owner<'a>(node: Node<'a>, text: &impl Fn(usize) -> Option<u8>) -> Option<Node<'a>> {
    let mut at = node;
    while is_attached(at) {
        at = at.next_named_sibling().filter(|next| near(at, *next, text))?;
    }
    (at != node && matches!(kind(at), ElementKind::Declaration | ElementKind::Field)).then_some(at)
}

/// `node` with its siblings on each side for as long as `joins` a nearer and a farther one.
pub(crate) fn joined(node: Node, before: impl Fn(Node, Node) -> bool, after: impl Fn(Node, Node) -> bool) -> (Node, Node) {
    let (mut first, mut last) = (node, node);
    let Some(parent) = node.parent() else { return (first, last) };
    // One walk: a node asks its parent for each sibling.
    let mut cursor = parent.walk();
    let siblings: Vec<_> = parent.named_children(&mut cursor).collect();
    let Some(index) = siblings.iter().position(|sibling| *sibling == node) else { return (first, last) };
    for sibling in siblings[..index].iter().rev() {
        if !before(first, *sibling) {
            break;
        }
        first = *sibling;
    }
    for sibling in &siblings[index + 1..] {
        if !after(last, *sibling) {
            break;
        }
        last = *sibling;
    }
    (first, last)
}

fn element(node: Node, text: &impl Fn(usize) -> Option<u8>) -> Element {
    let branches = branches(node, text);
    // A case with the labels before it.
    let own = branches.last().filter(|_| is_case(node)).cloned().unwrap_or(range(node, text));
    let kind = kind(node);
    let span = |(first, last): (Node, Node)| first.start_byte()..range(last, text).end;
    let near = |one: Node, other: Node| near(one, other, text);
    let in_code = node.is_named() && node.parent().is_some_and(has_statements);
    // Not a case's label.
    let first = node
        .parent()
        .filter(|parent| is_case(*parent))
        .map(|case| case_statements(case).map_or(usize::MAX, |(first, _)| first.start_byte()));
    let in_code = in_code && first.is_none_or(|first| node.start_byte() >= first);
    let before = |one: Node, sibling: Node| near(one, sibling) && first.is_none_or(|first| sibling.start_byte() >= first);
    let group = in_code.then(|| span(joined(node, before, near)));
    let run = match kind {
        ElementKind::Comment => {
            // Only white space between, and not those of a declaration with others.
            let owned = owner(node, text).is_some();
            let comments = |_: Node, sibling: Node| is_comment(sibling) && owner(sibling, text).is_some() == owned;
            Some(span(joined(node, comments, comments)))
        }
        ElementKind::Declaration | ElementKind::Field => {
            let attached = |one: Node, sibling: Node| near(one, sibling) && is_attached(sibling);
            Some(span(joined(node, attached, |_, _| false)))
        }
        ElementKind::Text => Some(text_run(node)),
        _ => None,
    };
    let inner = if kind == ElementKind::Text { (node.kind() != "CharData").then(|| node.byte_range()) } else { inner(node) };
    Element { range: own, kind, inner, group, parts: parts(node), branches, run }
}

/// With `outermost`, from the largest node that starts at the byte.
fn add(tree: &Tree, byte: usize, outermost: bool, text: &impl Fn(usize) -> Option<u8>, found: &mut Vec<Element>) {
    let root = tree.root_node();
    let mut node = root.descendant_for_byte_range(byte, byte + 1);
    // The parts of a string or comment are in it.
    let mut whole = node;
    while let Some(at) = whole {
        if literal(at).is_some() {
            node = whole;
        } else if is_interpolation(at) {
            break;
        }
        whole = at.parent();
    }
    while outermost
        && let Some(parent) =
            node.and_then(|node| node.parent()).filter(|parent| *parent != root && parent.start_byte() == byte && !is_case(*parent))
    {
        node = Some(parent);
    }
    while let Some(at) = node.filter(|node| *node != root) {
        if is_extra(at) {
            node = at.parent();
            continue;
        }
        let mut element = element(at, text);
        if element.kind == ElementKind::Token
            && at.parent().is_some_and(|parent| has_statements(parent) || kind(parent) == ElementKind::Block || tag(parent).is_some())
        {
            // A block's braces and a tag's angle brackets are no elements to select.
            element.range = byte..byte;
        }
        found.push(element);
        node = owner(at, text).or_else(|| at.parent());
    }
}

impl Syntax {
    /// The elements around a byte, the innermost first and without the whole text.
    /// `outermost` leaves out those in the largest that starts there.
    pub fn elements(&self, rope: &ropey::Rope, byte: usize, outermost: bool) -> Vec<Element> {
        let text = |byte| rope.get_byte(byte);
        let mut found = Vec::new();
        if let Some(parsed) = self.parsed.get() {
            let embedded = parsed.embedded.lock().unwrap_or_else(PoisonError::into_inner);
            let mut around: Vec<_> = embedded.iter().filter(|((_, start, end), _)| (*start..*end).contains(&byte)).collect();
            around.sort_by_key(|((_, start, end), _)| end - start);
            around.into_iter().filter_map(|(_, tree)| tree.as_ref()).for_each(|tree| add(tree, byte, outermost, &text, &mut found));
        }
        if let Some(tree) = self.tree() {
            add(tree, byte, outermost, &text, &mut found);
        }
        found.retain(|element| element.range.end <= rope.len_bytes());
        found
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use ropey::Rope;

    use super::*;
    use crate::Language;

    fn elements(name: &str, text: &str) -> Vec<(ElementKind, String, String)> {
        let byte = text.find('|').unwrap();
        let text = text.replacen('|', "", 1);
        let rope = Rope::from_str(&text);
        let syntax = Syntax::new(Language::for_path(Path::new(name)).unwrap());
        assert!(syntax.parse(&rope, None));
        let cut = |range: Option<Range<usize>>| range.map_or(String::new(), |range| text[range].to_owned());
        let elements = syntax.elements(&rope, byte, false).into_iter();
        elements.map(|e| (e.kind, cut(Some(e.range)), cut(e.inner.or(e.run).or(e.group)))).collect()
    }

    #[test]
    fn the_elements_around_a_place() {
        let found = elements("a.rs", "/// x\n#[a]\nfn f(a: u8) {\n    g(1, |b);\n    h();\n\n    i();\n}\n");
        let shown: Vec<_> = found.iter().map(|(kind, text, more)| (*kind, text.as_str(), more.as_str())).collect();
        assert_eq!(shown[0], (ElementKind::Other, "b", ""));
        assert_eq!(shown[1], (ElementKind::List, "(1, b)", "1, b"));
        assert_eq!(shown[2], (ElementKind::Other, "g(1, b)", ""));
        assert_eq!(shown[3], (ElementKind::Other, "g(1, b);", "g(1, b);\n    h();"));
        assert_eq!((shown[4].0, shown[4].2), (ElementKind::Block, "g(1, b);\n    h();\n\n    i();"));
        assert_eq!(shown[5].0, ElementKind::Declaration);
        assert!(shown[5].1.starts_with("fn f") && shown[5].2.starts_with("/// x\n#[a]\nfn"));
        assert_eq!(shown.len(), 6);
    }

    #[test]
    fn strings_and_comments_are_one_element() {
        let found = elements("a.java", "class A {\n    // a |b\n\n    // c\n    int d;\n}");
        assert_eq!(found[0], (ElementKind::Comment, "// a b".into(), "// a b".into()));
        let found = elements("a.java", "class A {\n    // a |b\n\n    // c\n}");
        assert_eq!(found[0].2, "// a b\n\n    // c");
        assert_eq!(elements("a.rs", "const A: &str = \"a|\\n\";")[0].1, "\"a\\n\"");
    }

    #[test]
    fn tags_have_what_is_between_them() {
        let found = |name: &str, text: &str| {
            let at = text.find('|').unwrap();
            let rope = Rope::from_str(&text.replace('|', ""));
            let syntax = Syntax::new(crate::Language::for_path(Path::new(name)).unwrap());
            syntax.parse(&rope, None);
            let shown = |range: &Range<usize>| rope.byte_slice(range.clone()).to_string();
            let elements = syntax.elements(&rope, at, false).into_iter();
            let parts = |element: Element| {
                let branches: Vec<_> = element.branches.iter().map(shown).collect();
                (element.kind, element.run.as_ref().map(shown).unwrap_or_default(), branches)
            };
            elements.map(parts).collect::<Vec<_>>()
        };
        let strings = |all: &[&str]| all.iter().map(|text| text.to_string()).collect::<Vec<_>>();
        let html = found("a.html", "<div>\n  a |b &amp; c <br>\n</div>");
        assert_eq!(html[0], (ElementKind::Text, "\n  a b &amp; c ".into(), Vec::new()));
        let parts = ["<div>\n  a b &amp; c <br>\n</div>", "\n  a b &amp; c <br>\n", "<div>", "</div>"];
        assert_eq!(html[1..], [(ElementKind::Other, String::new(), strings(&parts))]);
        let xml = found("a.xml", "<a><!-- 1 -->x<!-- 2 --> <!-- 3 -->\n<b>|c</b></a>");
        assert_eq!(xml[0], (ElementKind::Text, "c".into(), Vec::new()));
        assert_eq!(xml[1].2, strings(&["c", "<!-- 3 -->\n<b>c</b>", "<!-- 2 --> <!-- 3 -->\n<b>c</b>"]));
        assert_eq!(xml.len(), 3);
    }
}
