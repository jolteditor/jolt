// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/view/EditorPainter.java (paintLineMarkerSeparator)
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/view/XCorrector.java (lineSeparatorStart, lineSeparatorEnd)

//! The lines between methods.

use super::*;

impl Frame {
    /// Paints them over the right margin and the indent guides and under the text, from the text's left side to the margin.
    pub(super) fn paint_separators(
        &self,
        (first, last): (usize, usize),
        bounds: Bounds<Pixels>,
        text_area: Bounds<Pixels>,
        window: &mut Window,
    ) {
        let Some(color) = self.scheme.color("METHOD_SEPARATORS_COLOR").map(hsla) else { return };
        let separators = self.separators(first..last, text_area.size.width);
        let clip = text_area.right();
        let left = text_area.origin.x - self.scroll.x;
        let margin = left + px((self.right_margin as f32 * self.metrics.space_width).floor());
        // `LinePainter2D` paints the last pixel too.
        let right = if self.is_margin_shown() { (margin + px(1.)).min(clip) } else { clip };
        let mut painted = None;
        for at in separators.iter() {
            let line = Position { line: self.source.position_of(*at).0, column: 0 };
            let row = self.projection.as_ref().map_or(line, |projection| projection.visual(line)).line;
            // `getVisualLineAreaStartY`: above what is between the lines.
            let between = self.projection.as_ref().and_then(|view| view.empty_rows(row.checked_sub(1)?));
            let row = between.map_or(row, |rows| rows.start);
            if painted == Some(row) || !(first..=last).contains(&row) {
                continue;
            }
            painted = Some(row);
            let y = bounds.origin.y + self.line_height * row as f32 - self.scroll.y - px(1.);
            window.paint_quad(fill(Bounds::new(point(left, y), size(right - left, px(1.))), color));
        }
    }

    /// `EditorPainter.isMarginShown`.
    fn is_margin_shown(&self) -> bool {
        self.right_margin_shown && self.colors.right_margin.is_some()
    }
}
