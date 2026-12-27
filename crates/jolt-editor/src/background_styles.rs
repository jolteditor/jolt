// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/view/HighlighterVisualModel.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/view/BackgroundLayer.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/view/IterationState.java (LayerComparator)

//! The backgrounds of highlighters by their style: those of one layer and color make one shape, also across lines, so that only
//! the shape's own corners are rounded. The styles are filled from the bottom up.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::ops::Range;

use gpui::{Hsla, Rgba};

/// `BackgroundLayer`: the look and the place in the order of a background.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BackgroundLayer {
    pub color: Hsla,
    pub layer: i32,
    /// Whether it covers characters, and not whole lines: those are never rounded.
    pub is_exact: bool,
}

impl BackgroundLayer {
    /// `STYLE_ORDER`, after the layer.
    fn compare_styles(&self, other: &Self) -> Ordering {
        let argb = |color: Hsla| {
            let rgba = u32::from(Rgba::from(color));
            rgba.rotate_right(8) as i32
        };
        argb(self.color).cmp(&argb(other.color)).then(self.is_exact.cmp(&other.is_exact))
    }
}

struct Style<T> {
    layer: BackgroundLayer,
    /// The longest text that one of its highlighters covers.
    span: usize,
    parts: Vec<T>,
}

/// What highlighters fill, by style. `T` is a part of a shape.
pub struct BackgroundStyles<T> {
    styles: Vec<Style<T>>,
    /// The style and the text of each highlighter.
    covered: Vec<(usize, Range<usize>)>,
}

impl<T> Default for BackgroundStyles<T> {
    fn default() -> Self {
        Self { styles: Vec::new(), covered: Vec::new() }
    }
}

impl<T> BackgroundStyles<T> {
    /// Adds what a highlighter fills. `area` is the text it affects.
    pub fn add(&mut self, layer: BackgroundLayer, area: Range<usize>, parts: impl IntoIterator<Item = T>) {
        let id = self.styles.iter().position(|style| style.layer == layer).unwrap_or_else(|| {
            self.styles.push(Style { layer, span: 0, parts: Vec::new() });
            self.styles.len() - 1
        });
        let style = &mut self.styles[id];
        style.span = style.span.max(area.len());
        style.parts.extend(parts);
        self.covered.push((id, area));
    }

    /// Which style lies above which where they meet: of one layer, that of the highlighter over less text
    /// (`LayerComparator`: "prefer more specific region").
    fn edges(&self) -> HashSet<(usize, usize)> {
        let mut edges = HashSet::new();
        for (n, (first, area)) in self.covered.iter().enumerate() {
            for (second, other) in &self.covered[n + 1..] {
                let meets = area.start < other.end && other.start < area.end;
                if first == second || !meets || self.styles[*first].layer.layer != self.styles[*second].layer.layer {
                    continue;
                }
                match area.len().cmp(&other.len()) {
                    Ordering::Less => edges.insert((*first, *second)),
                    Ordering::Greater => edges.insert((*second, *first)),
                    Ordering::Equal => continue,
                };
            }
        }
        edges
    }

    /// `paintOrder`: the styles from the bottom up, by the layer, then the longest one first, but none before one that it lies
    /// above. Of styles that lie above each other in different places the first one goes first.
    pub fn from_the_bottom(self) -> impl Iterator<Item = (BackgroundLayer, Vec<T>)> {
        let edges = self.edges();
        let mut left: Vec<usize> = (0..self.styles.len()).collect();
        left.sort_by(|&a, &b| {
            let (a, b) = (&self.styles[a], &self.styles[b]);
            a.layer.layer.cmp(&b.layer.layer).then(b.span.cmp(&a.span)).then(a.layer.compare_styles(&b.layer))
        });
        let mut order = Vec::with_capacity(left.len());
        while !left.is_empty() {
            let is_ready = |id: &usize| !left.iter().any(|below| edges.contains(&(*id, *below)));
            let next = left.iter().position(is_ready).unwrap_or(0);
            order.push(left.remove(next));
        }
        let mut styles: Vec<_> = self.styles.into_iter().map(Some).collect();
        order.into_iter().filter_map(move |id| styles[id].take()).map(|style| (style.layer, style.parts))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(layer: i32, color: u32) -> BackgroundLayer {
        BackgroundLayer { color: gpui::rgb(color).into(), layer, is_exact: true }
    }

    fn order(added: &[(BackgroundLayer, Range<usize>)]) -> Vec<Vec<usize>> {
        let mut styles = BackgroundStyles::default();
        for (n, (layer, area)) in added.iter().enumerate() {
            styles.add(*layer, area.clone(), [n]);
        }
        styles.from_the_bottom().map(|(_, parts)| parts).collect()
    }

    #[test]
    fn one_style_is_one_shape() {
        let (green, blue) = (layer(1, 0x00ff00), layer(1, 0x0000ff));
        assert_eq!(order(&[(green, 0..4), (blue, 4..5), (green, 10..14)]), [vec![0, 2], vec![1]]);
        // Another layer is another style.
        assert_eq!(order(&[(layer(2, 0x00ff00), 0..4), (green, 10..14)]), [vec![1], vec![0]]);
        let lines = BackgroundLayer { is_exact: false, ..green };
        assert_eq!(order(&[(green, 0..4), (lines, 0..9)]), [vec![1], vec![0]]);
    }

    #[test]
    fn the_more_specific_one_lies_above() {
        let (green, blue) = (layer(1, 0x00ff00), layer(1, 0x0000ff));
        // Green covers the most, but where it meets blue it covers less.
        assert_eq!(order(&[(green, 0..40), (blue, 50..60), (green, 52..54)]), [vec![1], vec![0, 2]]);
        assert_eq!(order(&[(green, 0..40), (blue, 50..60)]), [vec![0], vec![1]]);
        // A higher layer lies above all the same.
        assert_eq!(order(&[(layer(2, 0x00ff00), 0..40), (blue, 5..6)]), [vec![1], vec![0]]);
        // Each above the other: by the order of styles.
        assert_eq!(order(&[(green, 0..40), (blue, 5..6), (blue, 50..60), (green, 52..54)]), [vec![0, 3], vec![1, 2]]);
    }
}
