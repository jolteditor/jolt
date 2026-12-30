//! What both Jolt and the worker of a project do with texts.

pub mod charset;
pub mod code_style;
pub mod document;
pub mod encodings;
pub mod file_mask;
pub mod file_types;
mod indents;
mod line_columns;

pub mod references;
pub mod replacement;
pub mod search;
pub mod snippet;
pub mod special_characters;
pub mod template_text;
pub mod unique_names;
pub mod usages;

pub use document::{Document, Opened};
pub use indents::{found_indents, indent_style};
pub use line_columns::{advance, visual_column};
