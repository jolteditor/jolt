//! Text comparison as IntelliJ's diff compares texts (`com.intellij.diff.comparison`): by lines,
//! then the words of the changed lines, offsets in UTF-16 code units as Java counts them.

mod by_char;
mod by_line;
mod by_word;
mod character;
mod chunk_optimizer;
#[cfg(test)]
mod intellij_tests;
mod iterable;
mod lcs;
mod manager;
pub mod patch;
pub mod patch_applier;
mod ranges_builder;
mod trim;

pub use by_word::DiffFragment;
pub use iterable::{DiffIterable, DiffTooBig, Range};
pub use manager::{
    InnerFragmentsPolicy, LineFragment, LineOffsets, compare_chars, compare_lines, compare_lines_inner, compare_ranges_inner,
    compare_words, process_blocks, squash, texts_equal,
};
pub use ranges_builder::{create_inner_ranges as line_status_inner_ranges, create_ranges as line_status_ranges};
pub use trim::{ComparisonPolicy, is_punctuation};

/// A text as the comparison reads it: UTF-16 code units, with the char index of each unit's
/// code point, to map the offsets back.
pub struct Utf16Text {
    pub units: Vec<u16>,
    char_at: Vec<usize>,
}

impl Utf16Text {
    pub fn new(text: &str) -> Self {
        let mut units = Vec::with_capacity(text.len());
        let mut char_at = Vec::with_capacity(text.len() + 1);
        for (index, ch) in text.chars().enumerate() {
            let mut buffer = [0u16; 2];
            for &unit in ch.encode_utf16(&mut buffer).iter() {
                units.push(unit);
                char_at.push(index);
            }
        }
        char_at.push(text.chars().count());
        Self { units, char_at }
    }

    /// The char index of a UTF-16 offset (an offset within a surrogate pair maps to its char).
    pub fn char_offset(&self, offset: usize) -> usize {
        self.char_at[offset]
    }
}
