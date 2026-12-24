// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from plugins/yaml/src/smart/YAMLStatementMover.kt.

use std::ops::Range;

use tree_sitter::Node;

use super::{Movement, Text, children, is_comment, parents, passes};

/// Mappings and sequences over several lines.
fn is_block(node: Node) -> bool {
    matches!(node.kind(), "block_mapping" | "block_sequence")
}

impl<'a> Text<'a> {
    fn column(&self, line: usize) -> usize {
        self.rope.line(line).chars().take_while(|c| *c == ' ').count()
    }

    fn is_comment_line(&self, line: usize) -> bool {
        self.first(self.start(line)..self.start(line + 1)).is_some_and(|at| self.rope.byte(at) == b'#')
    }

    /// The lines of a key or an item with what is in it. The grammar may count the comments after it to it; those are
    /// that stand deeper.
    fn part_lines(&self, part: Node<'a>) -> Range<usize> {
        let mut last = part;
        while let Some(inner) = children(last).into_iter().rfind(|child| !is_comment(*child)) {
            last = inner;
        }
        let (start, mut end) = (self.line(part.start_byte()), self.lines(last).end);
        let mut line = end;
        while line < self.rope.len_lines() && (self.is_blank(line) || self.is_comment_line(line) && self.column(line) > self.column(start))
        {
            line += 1;
            if !self.is_blank(line - 1) {
                end = line;
            }
        }
        start..end
    }

    /// The keys or items of a block, with the comments on lines of their own beside them.
    fn yaml_parts(&self, block: Node<'a>) -> Vec<Range<usize>> {
        children(block).into_iter().filter(|part| !is_comment(*part)).map(|part| self.part_lines(part)).collect()
    }

    /// A key or item goes past the next one of its mapping or list, a comment by itself. Others move as lines.
    pub(super) fn yaml(&self, lines: Range<usize>, down: bool) -> Option<Movement> {
        let within = self.start(lines.start)..self.start(lines.end);
        let (first, last) = (self.leaf(self.first(within.clone())?)?, self.leaf(self.last(within)?)?);
        let (own, others) = if first != last {
            let block = parents(first).find(|node| is_block(*node) && node.byte_range().contains(&last.start_byte()))?;
            let parts = self.yaml_parts(block);
            let part = |line: usize| parts.iter().find(|part| part.contains(&line)).cloned();
            (part(lines.start)?.start..part(lines.end - 1)?.end.max(lines.end), parts)
        } else if is_comment(first) {
            (lines.clone(), Vec::new())
        } else {
            return None;
        };
        let is_filled = |line: &usize| !self.is_blank(*line);
        let beside = if down { (own.end..self.rope.len_lines()).find(is_filled) } else { (0..own.start).rfind(is_filled) }?;
        let is_next = |other: &Range<usize>| if down { other.start == beside } else { other.end == beside + 1 };
        let other = if self.is_comment_line(beside) && self.column(beside) == self.column(own.start) {
            beside..beside + 1
        } else if others.is_empty() {
            let around = self.leaf(self.first(self.start(beside)..self.start(beside + 1))?)?;
            let parts = parents(around).filter(|node| is_block(*node)).flat_map(|block| self.yaml_parts(block));
            parts.filter(|other| is_next(other) && self.column(other.start) == self.column(own.start)).last()?
        } else {
            others.into_iter().find(is_next)?
        };
        Some(Movement::Lines(passes(own, other)))
    }
}
