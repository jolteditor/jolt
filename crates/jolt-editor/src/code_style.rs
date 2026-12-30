//! What is asked for the texts of files, such as how they are indented.

pub use jolt_text::code_style::*;

/// Set when the source may tell something else: open editors ask again (`CodeStyleSettingsListener`).
#[derive(Default)]
pub struct CodeStylesChanged;

impl gpui::Global for CodeStylesChanged {}
