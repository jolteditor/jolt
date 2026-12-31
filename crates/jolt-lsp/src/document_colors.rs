// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/features/inlayHintColor/LspDocumentColorCache.kt
// - platform/lsp-impl/src/impl/features/inlayHintColor/LspColorInlayRendering.kt

//! The colors written in a file (`textDocument/documentColor`).

use jolt_util::machine_path::MachinePath;
use lsp_types::*;

use crate::client::Client;
use crate::{path_to_uri, to_offset};

/// A color written at `offset`: its red, green, blue and alpha.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DocumentColor {
    pub offset: usize,
    pub rgba: [u8; 4],
}

impl DocumentColor {
    /// None for one whose components are out of range.
    fn new(found: &ColorInformation, text: &ropey::Rope) -> Option<Self> {
        let Color { red, green, blue, alpha } = found.color;
        let mut rgba = [0; 4];
        for (part, value) in rgba.iter_mut().zip([red, green, blue, alpha]) {
            // `roundToInt`.
            let value = (value * 255. + 0.5).floor();
            *part = (0. ..=255.).contains(&value).then_some(value as u8)?;
        }
        Some(Self { offset: to_offset(text, found.range.start)?, rgba })
    }
}

impl Client {
    /// Asks for the colors of an open file; the answer has none if the server can't say now.
    pub fn document_colors(&self, path: &MachinePath) -> Option<impl Future<Output = Option<Vec<DocumentColor>>> + Send + use<>> {
        if let ColorProviderCapability::Simple(false) = self.capabilities().color_provider? {
            return None;
        }
        let text = self.text(path)?;
        let response = self.request::<request::DocumentColor>(DocumentColorParams {
            text_document: TextDocumentIdentifier::new(path_to_uri(path).ok()?),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        });
        Some(async move {
            let found = response.await.inspect_err(|error| log::debug!("document colors: {error}")).ok()?;
            Some(found.iter().filter_map(|found| DocumentColor::new(found, &text)).collect())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn components_are_rounded_and_in_range() {
        let text = ropey::Rope::from_str("a { color: red; }\n");
        let color = |red, alpha| {
            let range = Range::new(Position::new(0, 11), Position::new(0, 14));
            DocumentColor::new(&ColorInformation { range, color: Color { red, green: 0.5, blue: 0., alpha } }, &text)
        };
        assert_eq!(color(1., 0.2), Some(DocumentColor { offset: 11, rgba: [255, 128, 0, 51] }));
        assert_eq!(color(1.01, 1.), None);
        assert_eq!(color(-0.1, 1.), None);
    }
}
