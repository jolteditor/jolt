// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/application/options/colors/FontEditorPreview.java
// - platform/platform-impl/src/com/intellij/application/options/colors/FontGlyphHashCache.kt

//! A text to try a font on, in a font of its own: parts of it are bold, and what another variant of the font changes blinks.

use std::ops::Range;
use std::sync::Arc;

use gpui::{Font, FontWeight};
use jolt_theme::{FontStyle as SchemeFontStyle, TextAttributes};

use super::diagnostics::{Folded, PaintedDiagnostic, Place};
use super::*;

const BOLD_START_MARKER: &str = "<bold>";
const BOLD_END_MARKER: &str = "</bold>";

/// `RangeBlinker`'s times, without the turn that ends it.
const BLINKS: usize = 4 * 2 - 1;

/// The font options of an editor that shows others than the settings'.
#[derive(Clone, Debug, PartialEq)]
pub struct EditorFont {
    pub font: Font,
    pub bold_weight: FontWeight,
    pub size: Pixels,
    pub spacing: Spacing,
}

/// The parts of the text, bold or not (`PreviewTextModel`), in characters.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct PreviewText {
    text: String,
    parts: Vec<(Range<usize>, bool)>,
}

impl PreviewText {
    /// `extractMarkersAndText`.
    fn new(raw: &str) -> Self {
        let mut this = Self::default();
        let mut length = 0;
        let mut add = |part: &str, is_bold: bool| {
            let start = length;
            length += part.chars().count();
            this.text.push_str(part);
            this.parts.push((start..length, is_bold));
        };
        let mut rest = raw;
        while !rest.is_empty() {
            let Some((plain, after)) = rest.split_once(BOLD_START_MARKER) else {
                add(rest, false);
                break;
            };
            let (bold, after) = after.split_once(BOLD_END_MARKER).unwrap_or((after, ""));
            add(plain, false);
            add(bold, true);
            rest = after;
        }
        this
    }

    fn raw(&self) -> String {
        let mut raw = String::new();
        let mut characters = self.text.chars();
        for (range, is_bold) in &self.parts {
            let part: String = characters.by_ref().take(range.len()).collect();
            if *is_bold {
                raw.extend([BOLD_START_MARKER, &part, BOLD_END_MARKER]);
            } else {
                raw.push_str(&part);
            }
        }
        raw
    }

    /// `documentChanged`: `old` characters at `offset` became `new`.
    fn changed(&mut self, text: String, offset: usize, old: usize, new: usize) {
        if self.text == text {
            return;
        }
        let length = text.chars().count();
        if offset == 0 && old > 0 && new == length {
            self.parts = vec![(0..length, false)];
        } else if new >= old {
            if self.parts.is_empty() {
                self.parts.push((0..0, false));
            }
            let (more, last) = (new - old, self.parts.len() - 1);
            for (i, (part, _)) in self.parts.iter_mut().enumerate() {
                if part.contains(&offset) || i == last && part.end <= offset {
                    part.end += more;
                } else if part.start > offset {
                    *part = part.start + more..part.end + more;
                }
            }
        } else {
            let deleted = offset..offset + (old - new);
            let mut before = 0;
            self.parts.retain_mut(|(part, _)| {
                let cut = deleted.end.min(part.end).saturating_sub(deleted.start.max(part.start));
                let is_gone = cut > 0 && cut == part.len();
                *part = part.start - before..part.end - cut - before;
                before += cut;
                !is_gone
            });
        }
        self.text = text;
    }

    /// `toggleBoldFont`.
    fn toggle(&mut self, toggled: Range<usize>) {
        let mut parts: Vec<(Range<usize>, bool)> = Vec::new();
        let mut glue = |range: Range<usize>, is_bold: bool| match parts.last_mut() {
            _ if range.is_empty() => {}
            Some((last, bold)) if *bold == is_bold => last.end += range.len(),
            _ => parts.push((range, is_bold)),
        };
        for (part, is_bold) in std::mem::take(&mut self.parts) {
            let (start, end) = (toggled.start.max(part.start), toggled.end.min(part.end));
            if start < end {
                glue(part.start..start, is_bold);
                glue(start..end, !is_bold);
                glue(end..part.end, is_bold);
            } else {
                glue(part, is_bold);
            }
        }
        self.parts = parts;
    }
}

impl Editor {
    /// `FontEditorPreview.createPreviewEditor`, to be edited. What is between `<bold>` and `</bold>` in `raw` is bold.
    pub fn font_sample(raw: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let preview = PreviewText::new(raw);
        let mut editor = Self::new(Arc::new(Document::from_text(&preview.text)), window, cx);
        editor.set_kind(EditorKind::Sample, cx);
        editor.preview_text = Some(preview);
        editor
    }

    /// Shows the text in a font of its own. Characters that other variants of the font show in another way blink
    /// (`blinkGlyphDifferences`).
    pub fn set_font(&mut self, font: EditorFont, window: &Window, cx: &mut Context<Self>) {
        let old = self.own_font.replace(font.clone());
        cx.notify();
        let Some(old) = old.filter(|old| old.font != font.font) else { return };
        if old.font.family != font.font.family {
            self.blink(Vec::new(), Some(0), cx);
            return;
        }
        let glyph = |font: &Font, character: char| jolt_ui::text_metrics::glyphs(&character.to_string(), font, window);
        let mut known = std::collections::HashMap::new();
        let mut differs = |character: char| {
            !character.is_control()
                && *known.entry(character).or_insert_with(|| glyph(&old.font, character) != glyph(&font.font, character))
        };
        let mut changed: Vec<Range<usize>> = Vec::new();
        for (i, _) in self.document.contents().chars().enumerate().filter(|(_, character)| differs(*character)) {
            match changed.last_mut() {
                Some(last) if last.end == i => last.end += 1,
                _ => changed.push(i..i + 1),
            }
        }
        self.blink(changed, Some(BLINKS), cx);
    }

    /// The text with its markers (`getRawText`).
    pub fn raw_preview_text(&self) -> String {
        self.preview_text.as_ref().map(PreviewText::raw).unwrap_or_default()
    }

    /// `RestorePreviewTextAction`.
    pub fn restore_preview_text(&mut self, raw: &str, cx: &mut Context<Self>) {
        let preview = PreviewText::new(raw);
        let text = preview.text.clone();
        self.preview_text = Some(preview);
        self.replace_whole_text(&text, cx);
        cx.notify();
    }

    /// `ToggleBoldFontAction`: the selected text.
    pub fn toggle_bold_font(&mut self, cx: &mut Context<Self>) {
        let (start, end) = self.selected_range();
        if let Some(preview) = &mut self.preview_text {
            preview.toggle(start..end);
            cx.notify();
        }
    }

    pub(super) fn preview_text_changed(&mut self, offset: usize, old: usize, new: usize) {
        if let Some(mut preview) = self.preview_text.take() {
            preview.changed(self.document.contents(), offset, old, new);
            self.preview_text = Some(preview);
        }
    }

    /// The bold parts, as `PreviewHighlighter` has them.
    pub(super) fn painted_bold(&self, place: Place) -> Option<Vec<PaintedDiagnostic>> {
        let bold = TextAttributes { font_style: SchemeFontStyle::Bold, ..TextAttributes::default() };
        let parts = self.preview_text.as_ref()?.parts.iter().filter(|(_, is_bold)| *is_bold);
        Some(parts.filter_map(|(range, _)| PaintedDiagnostic::new(range, Folded::Hidden, &bold, place)).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_are_taken_out_of_the_text() {
        let raw = "an <bold>Integrated\nDevelopment</bold> one<bold>é</bold>";
        let preview = PreviewText::new(raw);
        assert_eq!(preview.text, "an Integrated\nDevelopment oneé");
        assert_eq!(preview.parts, [(0..3, false), (3..25, true), (25..29, false), (29..30, true)]);
        assert_eq!(preview.raw(), raw);
        assert_eq!(PreviewText::new("a<bold>b").raw(), "a<bold>b</bold>");
        assert_eq!(PreviewText::new("").raw(), "");
    }

    #[test]
    fn parts_follow_the_text() {
        let raw = |preview: &PreviewText| preview.raw();
        let mut preview = PreviewText::new("ab<bold>cd</bold>ef");
        preview.changed("abcxdef".into(), 3, 0, 1);
        assert_eq!(raw(&preview), "ab<bold>cxd</bold>ef");
        // At its start it is in the part, at the end of the text in the last.
        preview.changed("ab-cxdef".into(), 2, 0, 1);
        preview.changed("ab-cxdef!".into(), 8, 0, 1);
        assert_eq!(raw(&preview), "ab<bold>-cxd</bold>ef!");
        preview.changed("a!".into(), 1, 7, 0);
        assert_eq!(raw(&preview), "a!");
        preview.changed("new".into(), 0, 2, 3);
        assert_eq!(preview.parts, [(0..3, false)]);
    }

    #[test]
    fn bold_is_toggled_in_each_part() {
        let mut preview = PreviewText::new("ab<bold>cd</bold>ef");
        preview.toggle(1..3);
        assert_eq!(preview.raw(), "a<bold>b</bold>c<bold>d</bold>ef");
        preview.toggle(1..3);
        assert_eq!(preview.raw(), "ab<bold>cd</bold>ef");
        preview.toggle(3..3);
        assert_eq!(preview.raw(), "ab<bold>cd</bold>ef");
    }
}
