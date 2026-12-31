// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/terminal/src/org/jetbrains/plugins/terminal/view/shellIntegration/impl/TerminalBlocksModelImpl.kt
// - plugins/terminal/src/org/jetbrains/plugins/terminal/view/shellIntegration/impl/TerminalCommandBlockImpl.kt

//! Command blocks: a prompt, the command and its output. The shell integration reports where they start.

/// A cell of a line, counted from the start of the line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Position {
    pub line: u64,
    pub cell: u32,
}

/// Ends where the next block starts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Block {
    /// The first line of the prompt.
    pub line: u64,
    /// The end of the prompt.
    pub command: Option<Position>,
    /// The command was started.
    pub is_started: bool,
    /// Set when the command has finished.
    pub exit_code: Option<i32>,
}

impl Block {
    /// The shell reads a command (`TerminalOutputStatus.TypingCommand`).
    pub fn is_typing(&self) -> bool {
        self.command.is_some() && !self.is_started
    }

    pub fn has_failed(&self) -> bool {
        self.exit_code.is_some_and(|code| code != 0)
    }
}

/// The blocks of a terminal in ascending order. There is always at least one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blocks(Vec<Block>);

/// Replaces the blocks from a line on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewBlocks {
    pub from: u64,
    pub blocks: Vec<Block>,
}

impl Default for Blocks {
    fn default() -> Self {
        Self(vec![Block::default()])
    }
}

impl Blocks {
    pub fn all(&self) -> &[Block] {
        &self.0
    }

    pub fn active(&self) -> &Block {
        self.0.last().expect("at least one block")
    }

    pub fn active_mut(&mut self) -> &mut Block {
        self.0.last_mut().expect("at least one block")
    }

    /// Starts a block, and removes those that it overwrites (`startNewBlock`).
    pub fn start(&mut self, line: u64) {
        self.0.retain(|block| block.line < line);
        self.0.push(Block { line, ..Block::default() });
    }

    /// Whether `trim` would change something.
    pub fn needs_trim(&self, first: u64, end: u64) -> bool {
        self.active().line >= end.max(first + 1) || self.0.get(1).is_some_and(|second| second.line <= first)
    }

    /// Removes the blocks without lines in a range (`trimBlocksBefore` and `trimBlocksAfter`).
    pub fn trim(&mut self, first: u64, end: u64) {
        let ended = self.0.partition_point(|block| block.line <= first).saturating_sub(1);
        self.0.drain(..ended);
        let last = *self.active();
        self.0.retain(|block| block.line < end.max(first + 1));
        if self.0.is_empty() {
            self.0.push(Block { line: first, ..Block::default() });
        }
        // The running command overwrote its own block, for example `clear`.
        if last.is_started && last.line != self.active().line {
            let active = self.active_mut();
            (active.is_started, active.exit_code) = (true, last.exit_code);
        }
    }

    /// What `before` needs to become this.
    pub fn changes_since(&self, before: &Self) -> Option<NewBlocks> {
        let same = self.0.iter().zip(&before.0).take_while(|(now, before)| now == before).count();
        let from = [&self.0, &before.0].into_iter().filter_map(|blocks| blocks.get(same)).map(|block| block.line).min()?;
        Some(NewBlocks { from, blocks: self.0[same..].to_vec() })
    }

    /// Returns `None` if the result isn't in order.
    pub fn with(&self, NewBlocks { from, blocks }: NewBlocks) -> Option<Self> {
        let kept = self.0.iter().copied().filter(|block| block.line < from);
        let all: Vec<_> = kept.chain(blocks).collect();
        (!all.is_empty() && all.is_sorted_by(|one, next| one.line < next.line)).then_some(Self(all))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(blocks: &Blocks) -> Vec<u64> {
        blocks.all().iter().map(|block| block.line).collect()
    }

    #[test]
    fn blocks_are_replaced_and_removed() {
        let mut blocks = Blocks::default();
        // The first prompt.
        blocks.start(0);
        [3, 8, 12].into_iter().for_each(|line| blocks.start(line));
        assert_eq!(lines(&blocks), [0, 3, 8, 12]);
        // The prompt is written again, as after a resize.
        blocks.start(12);
        blocks.start(9);
        assert_eq!(lines(&blocks), [0, 3, 8, 9]);
        // A block ends with the scrollback only when its last line is gone.
        assert!(!blocks.needs_trim(2, 10));
        blocks.trim(5, 10);
        assert_eq!(lines(&blocks), [3, 8, 9]);
        // `clear` removes the text of its own block.
        blocks.active_mut().is_started = true;
        assert!(blocks.needs_trim(5, 9));
        blocks.trim(5, 9);
        assert_eq!((lines(&blocks), blocks.active().is_started), (vec![3, 8], true));
        blocks.trim(20, 21);
        assert_eq!(lines(&blocks), [8]);
        assert!(!blocks.needs_trim(20, 21));
    }

    #[test]
    fn changes_are_applied() {
        let mut before = Blocks::default();
        [3, 8].into_iter().for_each(|line| before.start(line));
        let mut now = before.clone();
        assert_eq!(now.changes_since(&before), None);
        now.active_mut().exit_code = Some(1);
        now.start(11);
        let changes = now.changes_since(&before).unwrap();
        assert_eq!((changes.from, changes.blocks.len()), (8, 2));
        assert_eq!(before.with(changes), Some(now.clone()));
        let removed = before.changes_since(&now).unwrap();
        assert_eq!(now.with(removed), Some(before.clone()));
        assert_eq!(before.with(NewBlocks::default()), None);
        assert_eq!(before.with(NewBlocks { from: 9, blocks: vec![Block::default()] }), None);
    }
}
