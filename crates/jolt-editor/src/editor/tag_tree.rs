// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - xml/impl/src/com/intellij/codeInsight/daemon/impl/tagTreeHighlighting/XmlTagTreeHighlightingPass.java
// - xml/xml-psi-impl/src/com/intellij/codeInsight/daemon/impl/tagTreeHighlighting/XmlTagTreeHighlightingColors.java

//! The highlighted tags at the caret: those of one element, or of all around the caret, each in a color of its own with a line
//! in the gutter, if some of them have the same name.

use std::ops::Range;

use jolt_theme::Color;
use jolt_ui::breadcrumbs::{CrumbLook, CrumbState};

use super::*;
use crate::settings::TagTree;

/// `DEFAULT_COLORS`; the fifth in dark themes is `DarculaColors.BLUE`.
const COLORS: [Color; 6] = [
    Color::rgb(255, 0, 0),
    Color::rgb(255, 255, 0),
    Color::rgb(0, 255, 0),
    Color::rgb(0, 255, 255),
    Color::rgb(0, 0, 255),
    Color::rgb(255, 0, 255),
];
const DARK_BLUE: Color = Color::from_rgb(0x589DF6);

/// An element's tags, as characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Tagged {
    start: Option<Range<usize>>,
    end: Option<Range<usize>>,
}

/// The last answer, for the text and caret it was asked for.
pub(super) type Cache = std::cell::RefCell<Option<(ropey::Rope, usize, Rc<Vec<Tagged>>)>>;

/// The levels' colors.
fn base_colors(settings: TagTree, cx: &App) -> Vec<Color> {
    let theme = cx.theme();
    let color = |level: usize| {
        let default = if level % COLORS.len() == 4 && theme.is_dark() { DARK_BLUE } else { COLORS[level % COLORS.len()] };
        theme.editor_scheme().color(&format!("HTML_TAG_TREE_LEVEL{level}")).unwrap_or(default)
    };
    (0..settings.levels as usize).map(color).collect()
}

/// `UIUtil.makeTransparent`.
fn blended(color: Color, background: Color, opacity: f64) -> Color {
    each_channel(color, background, |color, background| background * (1. - opacity) + color * opacity)
}

/// `toLineMarkerColor`.
fn line_marker_color(gray: u8, color: Color) -> Color {
    each_channel(color, Color::rgb(gray, gray, gray), |color, gray| (gray * 0.6 + 0.32 * color).min(255.))
}

/// The color of an element's breadcrumb.
#[derive(Clone, Copy)]
pub(crate) struct TagColor(Color);

impl TagColor {
    /// `MyCrumbPresentation`, over the looks that crumbs have: the text's color, or in part that behind it if there is one.
    pub fn look(self, look: impl Fn(CrumbState) -> CrumbLook) -> impl Fn(CrumbState) -> CrumbLook {
        move |state| {
            let look = look(state);
            match look.background {
                Some(background) => {
                    let gpui::Rgba { r, g, b, .. } = background.into();
                    let [r, g, b] = [r, g, b].map(|channel| (channel * 255.).round() as u8);
                    CrumbLook { background: Some(hsla(blended(self.0, Color::rgb(r, g, b), 0.1))), ..look }
                }
                None => CrumbLook { foreground: Some(hsla(line_marker_color(0x92, self.0))), ..look },
            }
        }
    }
}

/// `getCrumbPresentations`: the colors of breadcrumbs that are elements with these tags, the innermost with the first, if some
/// have the same tag.
pub(crate) fn tag_crumb_colors(tags: &[Option<&str>], cx: &App) -> Vec<Option<TagColor>> {
    let settings = EditorSettings::get(cx).tag_tree;
    let mut known = std::collections::HashSet::new();
    let is_repeated = tags.iter().flatten().any(|tag| !known.insert(*tag));
    let colors = base_colors(settings, cx);
    if !settings.enabled || !is_repeated || colors.is_empty() {
        return vec![None; tags.len()];
    }
    let mut colors = colors.into_iter().cycle();
    let mut found: Vec<_> = tags.iter().rev().map(|tag| tag.and_then(|_| colors.next()).map(TagColor)).collect();
    found.reverse();
    found
}

fn each_channel(color: Color, other: Color, change: impl Fn(f64, f64) -> f64) -> Color {
    let channel = |a: u8, b: u8| change(a.into(), b.into()) as u8;
    Color::rgb(channel(color.r, other.r), channel(color.g, other.g), channel(color.b, other.b))
}

impl Editor {
    fn highlighted_tags(&self, cx: &App) -> Rc<Vec<Tagged>> {
        let settings = EditorSettings::get(cx).tag_tree;
        let has_tags = self.document.syntax().is_some_and(|syntax| syntax.language().has_tags());
        if !settings.enabled || !has_tags || self.embedded.is_some() || self.one_line || self.document.needs_parsing() {
            return Rc::default();
        }
        let caret = self.char_index(self.caret);
        let mut cache = self.tag_tree.borrow_mut();
        if let Some((rope, at, found)) = &*cache
            && rope.is_instance(self.document.rope())
            && *at == caret
        {
            return found.clone();
        }
        let rope = self.document.rope();
        let chars = |range: Option<Range<usize>>| range.map(|range| rope.byte_to_char(range.start)..rope.byte_to_char(range.end));
        let pairs = self.document.syntax().map(|syntax| syntax.highlighted_tags(rope, rope.char_to_byte(caret))).unwrap_or_default();
        let found = Rc::new(pairs.into_iter().map(|pair| Tagged { start: chars(pair.start), end: chars(pair.end) }).collect::<Vec<_>>());
        *cache = Some((rope.clone(), caret, found.clone()));
        found
    }

    pub(super) fn painted_tags(&self, place: diagnostics::Place, cx: &App) -> Vec<diagnostics::PaintedDiagnostic> {
        let tags = self.highlighted_tags(cx);
        let (settings, theme) = (EditorSettings::get(cx).tag_tree, cx.theme());
        let colors = if tags.len() > 1 {
            let (background, opacity) = (theme.editor_scheme().default_background(), f64::from(settings.opacity) * 0.01);
            base_colors(settings, cx).into_iter().map(|color| blended(color, background, opacity)).collect()
        } else {
            theme.scheme_attributes("MATCHED_TAG_NAME").and_then(|attributes| attributes.background).into_iter().collect::<Vec<_>>()
        };
        let mut painted = Vec::new();
        for (tag, color) in tags.iter().zip(colors) {
            for range in [&tag.start, &tag.end].into_iter().flatten() {
                let attributes = jolt_theme::TextAttributes { background: Some(color), ..Default::default() };
                painted.extend(diagnostics::PaintedDiagnostic::new(range, diagnostics::Folded::Hidden, &attributes, place));
            }
        }
        painted
    }

    /// The lines in the gutter along the elements, the outermost first: the first and last row, and the color.
    pub(super) fn tag_lines(&self, shown: impl Fn(Position) -> Position, cx: &App) -> Vec<(usize, usize, Hsla)> {
        let tags = self.highlighted_tags(cx);
        if tags.len() < 2 {
            return Vec::new();
        }
        let line = |(tag, color): (&Tagged, Color)| {
            let first = tag.start.as_ref().or(tag.end.as_ref())?.start;
            let last = tag.end.as_ref().or(tag.start.as_ref())?.end;
            let color = hsla(line_marker_color(239, color));
            Some((shown(self.position_of(first)).line, shown(self.position_of(last)).line, color))
        };
        let mut lines: Vec<_> = tags.iter().zip(base_colors(EditorSettings::get(cx).tag_tree, cx)).filter_map(line).collect();
        lines.reverse();
        lines
    }
}
