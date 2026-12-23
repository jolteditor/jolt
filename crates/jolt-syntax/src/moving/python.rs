// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from python/python-syntax/src/com/jetbrains/python/codeInsight/editorActions/moveUpDown/PyStatementMover.java.

use std::ops::Range;

use tree_sitter::Node;

use super::{Indent, Moved, Movement, Text, children, is_comment, parents, passes};
use crate::elements::child;
use crate::typing::{Literal, literal};

fn is_list(node: Node) -> bool {
    matches!(node.kind(), "block" | "module")
}

/// Under its decorators.
fn definition<'a>(node: Node<'a>) -> Node<'a> {
    node.child_by_field_name("definition").unwrap_or(node)
}

fn is_class(node: Node) -> bool {
    definition(node).kind() == "class_definition"
}

fn is_function(node: Node) -> bool {
    definition(node).kind() == "function_definition"
}

/// The blocks of a statement: its own, and those of its `else` and the like.
fn blocks(node: Node) -> Vec<Node> {
    let node = definition(node);
    let parts = children(node).into_iter();
    parts
        .filter_map(
            |part| if part.kind() == "block" { Some(part) } else { child(part, &["block"]).filter(|_| part.kind().ends_with("_clause")) },
        )
        .collect()
}

impl<'a> Text<'a> {
    fn starts_line(&self, node: Node) -> bool {
        self.first(self.start(self.line(node.start_byte()))..node.start_byte()).is_none()
    }

    /// The statements of a block, with the comments on lines of their own. Those before the first statement are before
    /// the block in the tree.
    fn list(&self, node: Node<'a>) -> Vec<Node<'a>> {
        let leading = std::iter::successors(node.prev_sibling(), |node| node.prev_sibling()).take_while(|node| is_comment(*node));
        let mut nodes: Vec<_> = leading.filter(|_| node.kind() == "block").collect();
        nodes.reverse();
        nodes.extend(children(node).into_iter().filter(|child| child.is_named()));
        nodes.retain(|node| !is_comment(*node) || self.starts_line(*node));
        nodes
    }

    /// The block that a statement or comment is in.
    fn list_of(&self, node: Node<'a>) -> Option<Node<'a>> {
        let next = std::iter::successors(node.next_sibling(), |node| node.next_sibling()).find(|node| !is_comment(*node));
        node.parent().filter(|parent| is_list(*parent)).or(next.filter(|next| next.kind() == "block"))
    }

    fn statement_at(&self, byte: usize) -> Option<Node<'a>> {
        let leaf = self.leaf(byte)?;
        // A comment on a line of its own.
        let line = self.start(self.line(leaf.start_byte()));
        if is_comment(leaf) {
            return match self.last(line..leaf.start_byte()) {
                Some(code) => self.statement_at(code),
                None => Some(leaf),
            };
        }
        parents(leaf).find(|node| node.parent().is_some_and(is_list))
    }

    /// `ifInsideString`: lines within a string in triple quotes move by themselves.
    fn is_in_long_string(&self, line: usize, down: bool) -> bool {
        let near = if down { line + 1 } else { line.wrapping_sub(1) };
        let Some(leaf) = self.first(self.start(line)..self.end(line)).and_then(|byte| self.leaf(byte)) else { return false };
        if near >= self.line_count() || near == 0 || literal(leaf) != Some(Literal::String) {
            return false;
        }
        let quoted = |line: usize| {
            let text = self.text(self.start(line)..self.end(line));
            ["'''", "\"\"\""].iter().any(|quotes| text.trim().starts_with(quotes) || text.trim().ends_with(quotes))
        };
        let lines = self.lines(leaf);
        lines.contains(&line) && lines.contains(&near) && lines.len() > 1 && !quoted(line) && !quoted(near)
    }

    pub(super) fn python(&self, lines: Range<usize>, down: bool) -> Option<Movement> {
        let bytes = self.start(lines.start)..self.start(lines.end);
        let (from, to) = (self.first(bytes.clone())?, self.last(bytes)?);
        if self.is_in_long_string(lines.start, down) {
            return None;
        }
        let (mut first, mut last) = (self.statement_at(from)?, self.statement_at(to)?);
        let contains = |one: Node, other: Node| one.start_byte() <= other.start_byte() && other.end_byte() <= one.end_byte();
        if contains(first, last) {
            last = first;
        } else if contains(last, first) {
            first = last;
        } else {
            let parent = parents(first).find(|node| contains(*node, last))?;
            let part = |node: Node<'a>| parents(node).take_while(|node| node.id() != parent.id()).last().unwrap_or(node);
            (first, last) = (part(first), part(last));
        }
        if !self.owns_lines_with_comment((first, last)) {
            return None;
        }
        let moved = self.python_movement(first, last, down);
        Some(moved.map_or(Movement::Prohibited, Movement::Lines))
    }

    fn owns_lines_with_comment(&self, nodes: (Node, Node)) -> bool {
        let (start, end) = (self.range(nodes.0).start, self.range(nodes.1).end);
        let rest = self.text(end..self.end(self.line(end)).max(end));
        self.first(self.start(self.line(start))..start).is_none() && (rest.trim().is_empty() || rest.trim().starts_with(['#', ';']))
    }

    /// `getDestinationScope`.
    fn python_movement(&self, first: Node<'a>, last: Node<'a>, down: bool) -> Option<Moved> {
        let own = self.lines_of((first, last));
        let near = if down { own.end } else { own.start.checked_sub(1)? };
        let edge = if down { last } else { first };
        // A comment may be between the parts of a statement.
        let list = self.list_of(edge).or(edge.parent())?;
        let contents = if is_list(list) { self.list(list) } else { Vec::new() };
        let at = |node: Node| contents.iter().position(|child| child.id() == node.id());
        let beside = |only_code: bool| {
            let next = |node: &&Node| !only_code || !is_comment(**node);
            let index = at(edge)?;
            if down { contents[index + 1..].iter().find(next).copied() } else { contents[..index].iter().rev().find(next).copied() }
        };
        let gives = |other: Range<usize>| Some(passes(own.clone(), other));
        if edge.kind() == "case_clause" {
            return gives(self.lines(beside(true)?));
        }
        let sibling = beside(true);
        if is_class(edge) || is_function(edge) && !sibling.is_some_and(is_class) {
            if let Some(sibling) = sibling {
                return gives(self.lines(sibling));
            }
        }

        let is_edge = beside(false).is_none();
        // The part of the statement around it, and the one after or before that.
        let owner = if list.kind() == "block" { list.parent() } else { None };
        let part = owner.and_then(|owner| {
            let statement = if owner.kind().ends_with("_clause") && owner.kind() != "case_clause" { owner.parent()? } else { owner };
            // The cases of a `match` go after each other, too.
            let blocks = if owner.kind() == "case_clause" {
                self.list(owner.parent()?).into_iter().filter_map(|case| child(case, &["block"])).collect()
            } else {
                blocks(statement)
            };
            let index = blocks.iter().position(|block| block.id() == list.id())?;
            if down { blocks.get(index + 1).copied() } else { index.checked_sub(1).map(|index| blocks[index]) }
        });
        // Out of a block doesn't take another line.
        if near >= self.line_count() && !(is_edge && list.kind() == "block") {
            return None;
        }
        if near < self.line_count() && self.is_blank(near) && (!down || list.kind() != "block" || !is_edge || part.is_some()) {
            return gives(near..near + 1);
        }

        let only_comments = first.id() == last.id() && is_comment(first);
        let enter = |block: Node<'a>, mut moved: Moved| {
            let inside = self.list(block);
            let next = if down { inside.first() } else { inside.last() }?;
            moved.indent = Some(Indent::Like(self.lines(*next).start));
            if let [only] = inside[..]
                && only.kind() == "pass_statement"
                && !only_comments
            {
                moved.removed = Some(self.lines(only).start);
            }
            Some(moved)
        };
        // Whether a block starts on a line of its own.
        let opens = |block: Node| block.parent().is_some_and(|parent| self.lines(parent).start < self.lines(block).start);

        // `moveOut`.
        if is_edge && let Some(owner) = owner {
            let leaves_pass = !contents
                .iter()
                .any(|node| !is_comment(*node) && (node.start_byte() < first.start_byte() || node.start_byte() > last.start_byte()));
            if let Some(part) = part.filter(|part| opens(*part)) {
                let inside = self.list(part);
                let other = if down { own.end..self.lines(*inside.first()?).start } else { self.lines(*inside.last()?).end..own.start };
                return enter(part, Moved { leaves_pass, ..passes(own.clone(), other) });
            }
            let statement = parents(owner).find(|node| node.parent().is_some_and(is_list) && node.kind() != "case_clause")?;
            let other = if down { own.end..own.end } else { self.lines(statement).start..own.start };
            return Some(Moved { indent: Some(Indent::Like(self.lines(statement).start)), leaves_pass, ..passes(own.clone(), other) });
        }

        // `moveInto`.
        let next = beside(false);
        if let Some(next) = next.filter(|next| !is_comment(*next)) {
            let mut inner = blocks(next);
            let block = if down { inner.first().copied() } else { inner.pop() };
            let block = block.and_then(|block| {
                let last = self.list(block).last().copied()?;
                if last.kind() == "case_clause" { (!down).then(|| child(last, &["block"]))? } else { Some(block) }
            });
            let decorated = down && next.kind() == "decorated_definition";
            if let Some(block) = block.filter(|block| opens(*block) && !decorated) {
                let other = if down { self.lines(next).start..self.lines(*self.list(block).first()?).start } else { own.start..own.start };
                return enter(block, passes(own.clone(), other));
            }
        }
        match next {
            Some(next) => gives(self.lines(next)),
            None => gives(near..near + 1),
        }
    }
}
