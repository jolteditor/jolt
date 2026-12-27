// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community, for syntax trees of any language:
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/moveLeftRight/MoveElementLeftRightActionHandler.java
// - java/java-frontback-impl/src/com/intellij/codeInsight/editorActions/moveLeftRight/JavaMoveLeftRightHandler.java
// - xml/xml-common/src/com/intellij/codeInsight/editorActions/moveLeftRight/XmlMoveLeftRightHandler.java

//! What Move Element Left/Right moves an element among: arguments, parameters, operands, attributes.

use std::ops::Range;

use tree_sitter::Node;

use super::{children, is_comment, parents};
use crate::{Syntax, markup};

/// `PsiPolyadicExpression`: the operands of the same operator are one list.
fn operands<'a>(node: Node<'a>, operator: &str, found: &mut Vec<Node<'a>>) {
    let nodes = children(node);
    match nodes[..] {
        [left, sign, right] if sign.kind() == operator => {
            if left.kind() == node.kind() {
                operands(left, operator, found)
            } else {
                found.push(left)
            }
            found.push(right);
        }
        _ => found.push(node),
    }
}

fn is_binary(node: Node) -> bool {
    let kinds = ["binary_expression", "binary_operator", "boolean_operator", "comparison_operator", "binary", "or_pattern", "union_type"];
    kinds.contains(&node.kind())
}

/// Where nodes with elements have the first sign between them.
const MANY: usize = 50;

/// `getMovableSubElements`.
fn movable(node: Node) -> Vec<Node> {
    let separator = if node.kind() == "trait_bounds" { "+" } else { "," };
    let is_tag = matches!(node.kind(), "start_tag" | "self_closing_tag" | "STag" | "EmptyElemTag");
    // A file or a list can have any number of children, and this is asked for on every frame.
    if node.children(&mut node.walk()).len() > MANY
        && !is_tag
        && !node.children(&mut node.walk()).take(MANY).any(|child| child.kind() == separator)
    {
        return Vec::new();
    }
    let nodes = children(node);
    if is_binary(node) {
        // The outermost with the operator has them all.
        let [_, sign, _] = nodes[..] else { return Vec::new() };
        let same = |parent: Node| parent.kind() == node.kind() && parent.child(1).is_some_and(|other| other.kind() == sign.kind());
        if node.parent().is_some_and(|parent| same(parent) && parent.child(0) == Some(node)) {
            return Vec::new();
        }
        let mut found = Vec::new();
        operands(node, sign.kind(), &mut found);
        return found;
    }
    match node.kind() {
        "modifiers" => return nodes,
        _ if is_tag => {
            return nodes.into_iter().filter(|child| markup::is_attribute(*child)).collect();
        }
        // Its arms end with commas, but have lines of their own.
        "match_block" | "ERROR" => return Vec::new(),
        _ => {}
    }
    let nodes: Vec<_> = nodes.into_iter().filter(|child| !is_comment(*child)).collect();
    let beside = |index: usize| nodes.get(index).is_some_and(|other| other.kind() == separator);
    let indices =
        (0..nodes.len()).filter(|index| nodes[*index].kind() != separator && (beside(index + 1) || *index > 0 && beside(index - 1)));
    indices.map(|index| nodes[index]).filter(|node| node.is_named() || node.child_count() > 0).collect()
}

impl Syntax {
    /// The elements that what is in the bytes `range` can change places with, itself among them.
    pub fn movable_elements(&self, range: Range<usize>) -> Option<Vec<Range<usize>>> {
        let root = self.tree()?.root_node();
        let list = |start: usize| {
            let end = range.end.max(start + 1);
            parents(root.descendant_for_byte_range(start, end)?).find_map(|node| {
                let elements: Vec<_> = movable(node).into_iter().map(|node| node.byte_range()).collect();
                let (first, last) = (elements.first()?, elements.last()?);
                let within = range.start >= first.start && range.end <= last.end;
                (elements.len() > 1 && within && (range.start >= first.end || range.end <= last.start)).then_some(elements)
            })
        };
        list(range.start).or_else(|| list(range.start.checked_sub(1).filter(|_| range.is_empty())?))
    }
}

/// `findRangeOfElementsToMove`: the first and the last of them.
fn selected(elements: &[Range<usize>], range: &Range<usize>, left: bool) -> Option<(usize, usize)> {
    let (first, last) = if range.is_empty() {
        let index = elements.iter().position(|element| element.start <= range.start && range.start <= element.end)?;
        (index, index)
    } else {
        let first = elements.iter().position(|element| range.start < element.end)?;
        (first, elements.iter().rposition(|element| range.end > element.start)?)
    };
    let fits = first <= last && if left { first > 0 } else { last + 1 < elements.len() };
    fits.then_some((first, last))
}

/// The bytes that move and those that they change places with.
pub fn element_movement(elements: &[Range<usize>], range: &Range<usize>, left: bool) -> Option<(Range<usize>, Range<usize>)> {
    let (first, last) = selected(elements, range, left)?;
    let other = if left { first - 1 } else { last + 1 };
    Some((elements[first].start..elements[last].end, elements[other].clone()))
}
