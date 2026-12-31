// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/application/options/colors/SimpleEditorPreview.java
// - platform/platform-impl/src/com/intellij/application/options/colors/FontEditorPreview.java
// - platform/platform-impl/src/com/intellij/application/options/colors/highlighting/HighlightData.java
// - platform/platform-impl/src/com/intellij/application/options/colors/highlighting/InlineElementData.java
// - platform/platform-impl/src/com/intellij/application/options/colors/highlighting/RendererWrapper.java

//! A text that shows what the keys of a color scheme look like, in a scheme of its own: places with the attributes of a key,
//! which blink when their key is chosen.

use std::ops::Range;
use std::sync::Arc;

use jolt_theme::EditorColorsScheme;
use jolt_util::machine_path::MachinePathBuf;

use super::diagnostics::{Folded, PaintedDiagnostic, Place};
use super::*;
use crate::markup::ADDITIONAL_SYNTAX_LAYER as LAYER;

/// `settings.setRightMargin(60)`.
pub(super) const RIGHT_MARGIN: usize = 60;
/// `SimpleEditorPreview.BLINK_COUNT`, without the turn that ends it.
const BLINKS: usize = 3 * 2 - 1;

/// A place with the attributes of a key in place of the syntax's (`HighlightData`).
#[derive(Clone, Debug, PartialEq)]
pub struct SampleMark {
    pub range: Range<usize>,
    pub key: &'static str,
    /// The color key that it is an example of instead (`getAdditionalColorKey`).
    pub color_key: Option<&'static str>,
    /// The hint that shows there (`InlineElementData`); the range is empty then.
    pub hint: Option<SharedString>,
    /// Its tooltip in the stripe.
    pub name: SharedString,
}

impl SampleMark {
    fn is_of(&self, key: &str) -> bool {
        self.key == key || self.color_key == Some(key)
    }
}

/// A text with its places, in the order that they end.
#[derive(Clone, Debug, Default)]
pub struct ColorSample {
    pub text: String,
    /// The name of a file in its language, or none for plain text.
    pub file: Option<MachinePathBuf>,
    pub marks: Vec<SampleMark>,
    /// What is folded, with itself as the placeholder.
    pub folded: Option<Range<usize>>,
    pub soft_margins: Vec<usize>,
}

#[derive(Default)]
pub(super) struct Sample {
    marks: Vec<SampleMark>,
    pub(super) soft_margins: Vec<usize>,
    /// The key whose places blink.
    chosen: Option<String>,
}

impl Editor {
    /// `SimpleEditorPreview`.
    pub fn color_sample(sample: ColorSample, scheme: Arc<EditorColorsScheme>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut document = Document::from_text(&sample.text);
        if let Some(file) = &sample.file {
            document.set_language(file);
        }
        let mut editor = Self::new(Arc::new(document), window, cx);
        editor.set_viewer(true, cx);
        if let Some(folded) = sample.folded {
            let placeholder = editor.document.text(folded.start, folded.end).into();
            editor.layout.folds.add_collapsed(folded, placeholder);
            editor.layout.forget();
        }
        let hint = |(id, mark): (usize, &SampleMark)| {
            let parts = vec![mark.hint.clone()?];
            Some(inlay_hints::InlayHint { offset: mark.range.start, parts, padding: (false, false), id, color: None, key: Some(mark.key) })
        };
        let hints = sample.marks.iter().enumerate().filter_map(hint).collect();
        editor.sample = Some(Sample { marks: sample.marks, soft_margins: sample.soft_margins, chosen: None });
        editor.show_sample_hints(hints, cx);
        editor.set_kind(EditorKind::Sample, cx);
        editor.set_scheme(scheme, cx);
        editor
    }

    /// Shows the text in a scheme of its own (`EditorEx.setColorsScheme`).
    pub fn set_scheme(&mut self, scheme: Arc<EditorColorsScheme>, cx: &mut Context<Self>) {
        self.stripe.update(cx, |stripe, cx| stripe.set_scheme(scheme.clone(), cx));
        self.horizontal.update(cx, |bar, cx| bar.set_scheme(scheme.clone(), cx));
        self.own_scheme = Some(scheme);
        self.update_stripe_marks(cx);
        cx.notify();
    }

    /// The scheme that the text shows in (`Editor.getColorsScheme`).
    pub(super) fn scheme<'a>(&'a self, cx: &'a App) -> &'a Arc<EditorColorsScheme> {
        self.own_scheme.as_ref().unwrap_or_else(|| cx.theme().editor_scheme())
    }

    /// `getBackgroundIgnoreForced`: that of the text, or of a file that can't be written if the scheme has a color for it.
    pub(super) fn background(&self, cx: &App) -> Hsla {
        self.own_background(cx).unwrap_or_else(|| hsla(self.scheme(cx).default_background()))
    }

    /// The same, but none if it is the theme's scheme's, which colors the island that the editor is in.
    pub(super) fn own_background(&self, cx: &App) -> Option<Hsla> {
        let read_only = self.scheme(cx).color("READONLY_BACKGROUND").filter(|_| self.is_write_protected());
        // `createConsoleColorScheme`.
        let console = || {
            let scheme = self.scheme(cx);
            (self.kind == EditorKind::Console).then(|| scheme.color("CONSOLE_BACKGROUND_KEY").unwrap_or(scheme.default_background()))
        };
        read_only.or_else(console).or_else(|| self.own_scheme.as_ref().map(|scheme| scheme.default_background())).map(hsla)
    }

    /// The marks as they are painted, the topmost first (`LayerComparator`: the shorter, then those with a color).
    pub(super) fn painted_marks(&self, sample: &Sample, place: Place, cx: &App) -> Vec<PaintedDiagnostic> {
        let scheme = self.scheme(cx);
        let mut marks: Vec<_> =
            self.shown_marks(sample).filter_map(|mark| Some((mark, scheme.attributes_or_fallback(mark.key)?))).collect();
        marks.sort_by_key(|(mark, attributes)| (mark.range.len(), attributes.foreground.is_none(), attributes.background.is_none()));
        marks.into_iter().filter_map(|(mark, attributes)| PaintedDiagnostic::new(&mark.range, Folded::Shown, attributes, place)).collect()
    }

    /// `HighlightData.addHighlToView` leaves bad characters to the syntax.
    fn shown_marks<'a>(&'a self, sample: &'a Sample) -> impl Iterator<Item = &'a SampleMark> {
        sample.marks.iter().filter(|mark| mark.hint.is_none() && mark.key != "BAD_CHARACTER")
    }

    /// Where the marks take the place of the syntax's attributes (`TextAttributes.ERASE_MARKER`), in the text's order.
    pub(super) fn erased(&self, cx: &App) -> Vec<Range<usize>> {
        let Some(sample) = &self.sample else { return Vec::new() };
        let scheme = self.scheme(cx);
        let marks = self.shown_marks(sample).filter(|mark| scheme.attributes_or_fallback(mark.key).is_some());
        joined(marks.map(|mark| mark.range.clone()).collect())
    }

    /// Their marks in the stripe: the place, the color, the layer and the tooltip.
    pub(super) fn sample_stripe_marks(&self, cx: &App) -> Vec<(Range<usize>, Hsla, i32, SharedString)> {
        let Some(sample) = &self.sample else { return Vec::new() };
        let scheme = self.scheme(cx);
        let color = |mark: &SampleMark| scheme.attributes_or_fallback(mark.key)?.error_stripe.map(hsla);
        self.shown_marks(sample).filter_map(|mark| Some((mark.range.clone(), color(mark)?, LAYER, mark.name.clone()))).collect()
    }

    /// The key whose hints have a frame now.
    pub(super) fn blinking_hints(&self) -> Option<&str> {
        self.sample.as_ref()?.chosen.as_deref().filter(|_| self.blinker_shows())
    }

    /// Lets the places of `key` blink, those in the syntax if no mark has it, and scrolls to the first if none is in view
    /// (`blinkSelectedHighlightType`).
    pub fn blink_key(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(sample) = &mut self.sample else { return };
        sample.chosen = Some(key.to_owned());
        let marks = sample.marks.iter().filter(|mark| mark.is_of(key));
        let mut places: Vec<_> = marks.map(|mark| mark.range.clone()).collect();
        if places.is_empty() {
            let spans = self.document.highlights(0..self.document.len_chars());
            places = spans.into_iter().filter(|span| span.keys.contains(&key)).map(|span| span.range).collect();
        }
        let first = places.iter().map(|place| place.start).min();
        let is_in_view = places.iter().any(|place| self.is_in_view(place.start, cx));
        self.blink(joined(places.into_iter().filter(|place| !place.is_empty()).collect()), Some(BLINKS), cx);
        if let Some(first) = first.filter(|_| !is_in_view) {
            // `ScrollType.MAKE_VISIBLE`: what isn't in view gets to its center.
            self.move_caret_and_center(first, cx);
            if self.once_shown.is_some() {
                // In the empty view that it is until it shows, IntelliJ's center is the top.
                self.once_shown = Some(super::FirstScroll::Top);
            }
        }
        cx.notify();
    }

    /// The keys that the character at `offset` is an example of, the most special first (`navigate`).
    pub fn sample_keys(&self, offset: usize) -> Vec<&'static str> {
        let marks = self.sample.iter().flat_map(|sample| &sample.marks);
        if let Some(mark) = marks.into_iter().find(|mark| mark.range.contains(&offset)) {
            return vec![mark.color_key.unwrap_or(mark.key)];
        }
        let spans = self.document.highlights(offset..(offset + 1).min(self.document.len_chars()));
        let keys = spans.iter().find(|span| span.range.contains(&offset)).map(|span| span.keys.to_vec());
        keys.unwrap_or_else(|| vec!["TEXT"])
    }
}

/// `ranges` in the text's order, those that touch as one.
fn joined(mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.sort_by_key(|range| (range.start, range.end));
    let mut joined: Vec<Range<usize>> = Vec::new();
    for range in ranges {
        match joined.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => joined.push(range),
        }
    }
    joined
}

#[cfg(test)]
mod tests {
    use super::joined;

    #[test]
    fn places_that_touch_are_one() {
        assert_eq!(joined(vec![8..9, 0..3, 3..5, 1..2]), [0..5, 8..9]);
    }
}
