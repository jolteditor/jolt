// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/SimpleColoredComponent.java
// - platform/util/ui/src/com/intellij/util/ui/UIUtil.java (drawSearchMatch)
// - platform/platform-api/src/com/intellij/ui/speedSearch/SpeedSearchUtil.java (applySpeedSearchHighlighting)
// - platform/platform-impl/src/com/intellij/openapi/vcs/changes/issueLinks/LinkMouseListenerBase.java

//! Text in fragments of their own weight and color, with an icon before them, as
//! `SimpleColoredComponent` (and so `ColoredTreeCellRenderer` and `ColoredListCellRenderer`)
//! paints it: the icon after the left `ipad`, the text after the icon-text gap and a private
//! 1 pixel border, each fragment where the one before ends by its width with integer metrics, the
//! text on the component's baseline.

use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, FontWeight, Hsla, InteractiveElement as _, IntoElement, ParentElement, RenderOnce, SharedString, StatefulInteractiveElement as _,
    Styled, Window, div, px,
};

use crate::bookmark_icon::BookmarkIcon;
use crate::{ActiveTheme, FontMetrics, icon};

/// `myIpad`'s left inset (`JBInsets.create(1, 2)`).
pub const IPAD_LEFT: f32 = 2.;
/// `myIpad`'s top and bottom.
pub const IPAD_TOP: f32 = 1.;
/// `myIconTextGap`.
pub const ICON_TEXT_GAP: f32 = 2.;
/// The empty border `SimpleColoredComponent` keeps before its text.
pub const TEXT_BORDER: f32 = 1.;
/// The icons a renderer shows.
pub const ICON_SIZE: f32 = 16.;

/// The color of a wave under a text (`SimpleTextAttributes.getWaveColor`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WaveColor {
    Own(Hsla),
    /// The text's, also over a search match: `STYLE_WAVED` without a color.
    OfText,
}

/// A run of text and how it is drawn (`SimpleTextAttributes`).
#[derive(Clone, Debug)]
pub struct Fragment {
    pub text: SharedString,
    pub weight: FontWeight,
    pub color: Hsla,
    /// `STYLE_UNDERLINE`, as a link's text has it.
    pub underline: bool,
    pub smaller: bool,
    /// `STYLE_SEARCH_MATCH`: a speed search's match, painted over its highlight in dark text.
    pub search_match: bool,
    /// `STYLE_STRIKEOUT`.
    pub strikeout: bool,
    /// `STYLE_ITALIC`.
    pub italic: bool,
    /// `STYLE_WAVED`.
    pub wave: Option<WaveColor>,
    /// Its tag: what a click on it in a [`ColoredCell`] does.
    pub link: Option<FragmentLink>,
}

/// What a fragment does as a link, over which the pointer is a hand (`LinkMouseListenerBase`).
#[derive(Clone)]
pub struct FragmentLink {
    click: Rc<dyn Fn(&mut Window, &mut App)>,
    hover: Option<Rc<dyn Fn(bool, &mut Window, &mut App)>>,
}

impl FragmentLink {
    pub fn new(click: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self { click: Rc::new(click), hover: None }
    }

    /// Hears whether the pointer is over it.
    pub fn on_hover(mut self, hover: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.hover = Some(Rc::new(hover));
        self
    }
}

impl std::fmt::Debug for FragmentLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FragmentLink")
    }
}

impl Fragment {
    pub fn new(text: impl Into<SharedString>, color: Hsla) -> Self {
        Self {
            text: text.into(),
            weight: FontWeight::NORMAL,
            color,
            underline: false,
            smaller: false,
            search_match: false,
            strikeout: false,
            italic: false,
            wave: None,
            link: None,
        }
    }

    pub fn bold(text: impl Into<SharedString>, color: Hsla) -> Self {
        Self {
            text: text.into(),
            weight: FontWeight::SEMIBOLD,
            color,
            underline: false,
            smaller: false,
            search_match: false,
            strikeout: false,
            italic: false,
            wave: None,
            link: None,
        }
    }

    /// The text as `Graphics.drawString` shows it: a tab takes no room.
    fn shown(&self) -> SharedString {
        if self.text.contains('\t') { self.text.replace('\t', "").into() } else { self.text.clone() }
    }

    /// SimpleTextAttributes.STYLE_SMALLER and UIUtil.getFontSize(SMALL).
    pub fn smaller(mut self) -> Self {
        self.smaller = true;
        self
    }
    fn size(&self, base: gpui::Pixels) -> gpui::Pixels {
        if self.smaller { crate::fonts::small_font_size(base) } else { base }
    }

    pub fn search_match(mut self, search_match: bool) -> Self {
        self.search_match = search_match;
        self
    }

    pub fn underline(mut self, underline: bool) -> Self {
        self.underline = underline;
        self
    }

    pub fn strikeout(mut self, strikeout: bool) -> Self {
        self.strikeout = strikeout;
        self
    }

    pub fn italic(mut self, italic: bool) -> Self {
        self.italic = italic;
        self
    }

    pub fn wave(mut self, color: Hsla) -> Self {
        self.wave = Some(WaveColor::Own(color));
        self
    }

    /// `SimpleColoredComponent.append` with a tag.
    pub fn link(mut self, link: FragmentLink) -> Self {
        self.link = Some(link);
        self
    }

    fn font(&self, base: &gpui::Font) -> gpui::Font {
        let style = if self.italic { gpui::FontStyle::Italic } else { base.style };
        gpui::Font { weight: self.weight, style, ..base.clone() }
    }

    pub fn weight(mut self, weight: FontWeight) -> Self {
        self.weight = weight;
        self
    }
}

/// A component's font (`setFont`).
#[derive(Clone)]
pub struct CellFont {
    font: gpui::Font,
    size: gpui::Pixels,
}

impl CellFont {
    /// The label font, `size` large.
    pub fn label(size: gpui::Pixels, cx: &App) -> Self {
        Self { font: crate::fonts::ui_font(&cx.theme().ui_font_family), size }
    }

    /// The editor's font (`EditorColorsScheme.getFont`).
    pub fn editor(cx: &App) -> Self {
        Self { font: cx.theme().editor_font(), size: cx.theme().editor_font_size }
    }

    /// `EditorUtil.getEditorFont`: the one for lists and the like, 4 less in presentation mode whatever its scale.
    pub fn of_editors(cx: &App) -> Self {
        let less = if crate::ide_scale::is_presentation_mode(cx) { 4. / crate::ide_scale::factor() } else { 0. };
        Self { size: cx.theme().editor_font_size - gpui::px(less), ..Self::editor(cx) }
    }

    pub fn sized(self, size: gpui::Pixels) -> Self {
        Self { size, ..self }
    }

    pub fn font(&self) -> &gpui::Font {
        &self.font
    }

    pub fn size(&self) -> gpui::Pixels {
        self.size
    }

    pub fn metrics(&self, weight: FontWeight, cx: &App) -> FontMetrics {
        FontMetrics::new(&self.font.family, self.size, weight, cx)
    }

    /// `FontMetrics.charWidth`.
    pub fn char_width(&self, c: char, window: &Window) -> f32 {
        f32::from(crate::text_metrics::java_string_width(c.encode_utf8(&mut [0; 4]), &self.font, self.size, window))
    }
}

/// Fragments side by side from the left of a relative element: each where the one before ends,
/// by its `TextLayout` width (`SimpleColoredComponent.doPaintText`). Empty fragments take
/// no room.
pub fn fragments(texts: impl IntoIterator<Item = Fragment>, window: &Window, cx: &App) -> gpui::Div {
    fragments_in(texts, 0., &CellFont::label(cx.theme().ui_font_size, cx), window, cx)
}

/// A wave (`EffectPainter.WAVE_UNDERSCORE`) under a text `width` wide, a pixel below its baseline, which is where the caller has to put
/// the element's top. The wave goes by the place in the component, where the text starts at `start`.
pub fn wave(color: Hsla, start: f32, width: f32, font: (&SharedString, gpui::Pixels, FontWeight), cx: &App) -> gpui::Canvas<()> {
    let (family, font_size, weight) = (font.0.clone(), font.1, font.2);
    let font = FontMetrics::new(&family, font_size, weight, cx);
    let descent = font.descent.max(2) as f32;
    let paint = move |bounds: gpui::Bounds<gpui::Pixels>, _, window: &mut Window, cx: &mut App| {
        crate::text_effect::paint(
            crate::text_effect::Effect::WaveUnderscore,
            f32::from(bounds.left()) - start,
            start,
            start + width,
            f32::from(bounds.top()) + 1.,
            color,
            crate::text_effect::Metrics { family: &family, font_size, font, descent },
            window,
            cx,
        );
    };
    gpui::canvas(|_, _, _| {}, paint).absolute().w(px(width)).h(px(1. + descent))
}

/// `fragments` in a component with a font of its own, whose texts start at `start`.
fn fragments_in(texts: impl IntoIterator<Item = Fragment>, start: f32, cell_font: &CellFont, window: &Window, cx: &App) -> gpui::Div {
    let (family, font_size, base) = (&cell_font.font.family, cell_font.size, &cell_font.font);
    let mut x = 0_f32;
    let mut row = div().relative().h_full().font(base.clone()).text_size(font_size);
    for fragment in texts.into_iter().filter(|fragment| !fragment.text.is_empty()) {
        let font = fragment.font(base);
        let size = fragment.size(font_size);
        let width = crate::text_metrics::java_text_width(&fragment.shown(), &font, size, window);
        // `SimpleColoredComponent.drawTextAttributes`: the lines start and end at whole points.
        let (line_x, line_width) = (x.floor(), width.floor());
        // `SimpleColoredComponent.doPaintText`: an underline below the baseline, which the
        // caller puts the ascent into the line (`EffectPainter2D.LINE_UNDERSCORE`).
        let underline = fragment.underline.then(|| {
            let metrics = FontMetrics::new(family, font_size, fragment.weight, cx);
            let (offset, thickness) =
                FontMetrics::underline(family, font_size, fragment.weight, metrics.descent as f32, window.scale_factor());
            let baseline = metrics.exact_ascent();
            div().absolute().left(px(line_x)).top(px(baseline + offset)).w(px(line_width)).h(px(thickness)).bg(fragment.color)
        });
        // `EffectPainter2D.STRIKE_THROUGH`, not over a search match.
        let strikeout = (fragment.strikeout && !fragment.search_match).then(|| {
            let metrics = FontMetrics::new(family, font_size, fragment.weight, cx);
            let (offset, thickness) = metrics.strikeout(family, font_size, window.scale_factor());
            let top = px(metrics.exact_ascent() - offset);
            div().absolute().left(px(line_x)).top(top).w(px(line_width)).h(px(thickness)).bg(fragment.color)
        });
        let wave = fragment.wave.map(|color| {
            let color = if let WaveColor::Own(own) = color { own } else { fragment.color };
            let baseline = px(FontMetrics::new(family, font_size, fragment.weight, cx).exact_ascent());
            wave(color, start + line_x, line_width, (family, font_size, fragment.weight), cx).left(px(line_x)).top(baseline)
        });
        row = row
            .child(
                div()
                    .absolute()
                    .when(fragment.smaller, |d| {
                        let base = FontMetrics::new(family, font_size, fragment.weight, cx);
                        let small = FontMetrics::new(family, size, fragment.weight, cx);
                        d.text_size(size).line_height(small.line_height()).top(px(base.exact_ascent() - small.exact_ascent()))
                    })
                    .when(!fragment.smaller, |d| d.top_0())
                    .left(px(x))
                    .whitespace_nowrap()
                    .font_weight(fragment.weight)
                    .when(fragment.italic, |d| d.italic())
                    .text_color(fragment.color)
                    .child(fragment.shown()),
            )
            .children(underline)
            .children(strikeout)
            .children(wave);
        x += width;
    }
    row
}

/// The width the fragments take.
pub fn fragments_width(texts: &[Fragment], window: &Window, cx: &App) -> f32 {
    fragments_width_in(texts, &CellFont::label(cx.theme().ui_font_size, cx), window)
}

/// The width they take in another font than the label's.
pub fn fragments_width_in(texts: &[Fragment], cell_font: &CellFont, window: &Window) -> f32 {
    texts
        .iter()
        .map(|fragment| {
            let font = fragment.font(&cell_font.font);
            crate::text_metrics::java_text_width(&fragment.shown(), &font, fragment.size(cell_font.size), window)
        })
        .sum()
}

/// A `SimpleColoredComponent` filling its parent: an optional icon and the fragments, laid out for
/// a component of `height` (a tree's or list's row).
#[derive(IntoElement, Clone)]
pub struct ColoredCell {
    icon: Option<SharedString>,
    icon_size: (f32, f32),
    /// Before the icon, or without one (`RowIcon`).
    bookmark: Option<BookmarkIcon>,
    /// Draws the icon's shapes in a color.
    icon_stroke: Option<Hsla>,
    /// The icon's slot, in which it is centered and which stays without one (a `LayeredIcon` over an
    /// `EmptyIcon`), or none where the icon takes its own room.
    icon_slot: Option<f32>,
    /// Drawn over the icon (`IconLayerProvider`).
    icon_layer: Option<SharedString>,
    /// Behind the icon, over the selection's background.
    icon_background: Option<Hsla>,
    fragments: Vec<Fragment>,
    height: f32,
    /// `myIpad`'s left and right insets.
    ipad: (f32, f32),
    /// `setIconTextGap`.
    icon_gap: f32,
    /// The component's border's insets at the sides, which only the text keeps clear of.
    border: f32,
    /// The component's border above and below, which only a search match's highlight covers.
    insets: (f32, f32),
    /// `setFont`: the font, when not the label's.
    font: Option<CellFont>,
}

impl ColoredCell {
    pub fn new(height: f32) -> Self {
        Self {
            icon: None,
            icon_size: (ICON_SIZE, ICON_SIZE),
            bookmark: None,
            icon_stroke: None,
            icon_slot: None,
            icon_layer: None,
            icon_background: None,
            fragments: Vec::new(),
            height,
            ipad: (IPAD_LEFT, IPAD_LEFT),
            icon_gap: ICON_TEXT_GAP,
            border: 0.,
            insets: (0., 0.),
            font: None,
        }
    }

    /// `setBorder` with an empty one `top` above and `bottom` below, in the cell's height.
    pub fn insets(mut self, top: f32, bottom: f32) -> Self {
        self.insets = (top, bottom);
        self
    }

    /// `setFont`.
    pub fn font(mut self, font: CellFont) -> Self {
        self.font = Some(font);
        self
    }

    fn cell_font(&self, cx: &App) -> CellFont {
        self.font.clone().unwrap_or_else(|| CellFont::label(cx.theme().ui_font_size, cx))
    }

    /// `setIpad`: the room at the left and the right.
    pub fn ipad(mut self, left: f32, right: f32) -> Self {
        self.ipad = (left, right);
        self
    }

    /// `setIconTextGap`: the room between the icon and the text.
    pub fn icon_gap(mut self, gap: f32) -> Self {
        self.icon_gap = gap;
        self
    }

    /// The border a table gives a renderer (`TableCellState.updateRenderer`).
    pub fn table_border(mut self) -> Self {
        self.border = crate::table::CELL_INSET;
        self
    }

    /// Every cell keeps an icon slot `size` wide (`ActionsTree.getEvenIcon`), its icon in the middle.
    pub fn icon_slot(mut self, size: f32) -> Self {
        self.icon_slot = Some(size);
        self
    }

    /// A mark over the icon (`IconLayerProvider.getLayerIcon`), as large as it.
    pub fn icon_layer(mut self, path: impl Into<SharedString>) -> Self {
        self.icon_layer = Some(path.into());
        self
    }

    /// `setTransparentIconBackground(false)`, a table cell's default: the selection leaves out the icon, which lies on the table's own
    /// background (`doPaintIcon`).
    pub fn icon_background(mut self, color: Hsla) -> Self {
        self.icon_background = Some(color);
        self
    }

    pub fn icon(mut self, path: impl Into<SharedString>) -> Self {
        self.icon = Some(path.into());
        self
    }

    /// The icon's own size, where it can be another than usual (`Icon.getIconWidth`).
    pub fn icon_size(mut self, size: (f32, f32)) -> Self {
        self.icon_size = size;
        self
    }

    /// A bookmark's icon before the cell's own.
    pub fn bookmark(mut self, icon: BookmarkIcon) -> Self {
        self.bookmark = Some(icon);
        self
    }

    /// `HighlightDisplayLevel`'s icons, whose color is the color scheme's.
    pub fn icon_stroke(mut self, color: Hsla) -> Self {
        self.icon_stroke = Some(color);
        self
    }

    /// `append`: a fragment of text.
    pub fn append(mut self, fragment: Fragment) -> Self {
        self.fragments.push(fragment);
        self
    }

    /// Makes a link of the last fragment.
    pub fn link_at_end(mut self, link: FragmentLink) -> Self {
        if let Some(last) = self.fragments.last_mut() {
            last.link = Some(link);
        }
        self
    }

    /// `SpeedSearchUtil.applySpeedSearchHighlighting` with the main text only: the first
    /// `main_fragments` fragments' text, where `ranges` (byte ranges in that text) split them and
    /// mark the parts inside as search matches (`STYLE_SEARCH_MATCH`).
    pub fn highlight_matches(mut self, main_fragments: usize, ranges: &[std::ops::Range<usize>]) -> Self {
        if ranges.is_empty() {
            return self;
        }
        let main = main_fragments.min(self.fragments.len());
        let rest = self.fragments.split_off(main);
        let mut offset = 0;
        let mut split = Vec::new();
        for fragment in self.fragments.drain(..) {
            let text = fragment.text.to_string();
            let (start, end) = (offset, offset + text.len());
            offset = end;
            // The fragment's boundaries: its own ends and the ranges' ends inside it.
            let mut cuts = vec![start, end];
            for range in ranges {
                for edge in [range.start, range.end] {
                    if edge > start && edge < end {
                        cuts.push(edge);
                    }
                }
            }
            cuts.sort_unstable();
            cuts.dedup();
            for pair in cuts.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                let inside = ranges.iter().any(|range| range.start <= a && b <= range.end);
                let mut part = fragment.clone();
                part.text = text[a - start..b - start].to_owned().into();
                part.search_match = fragment.search_match || inside;
                split.push(part);
            }
        }
        split.extend(rest);
        self.fragments = split;
        self
    }

    /// A wave under the first fragment, if there is a `color` for it.
    pub fn wave_under_first(mut self, color: Option<Hsla>) -> Self {
        if let Some((first, color)) = self.fragments.first_mut().zip(color) {
            first.wave = Some(WaveColor::Own(color));
        }
        self
    }

    /// The first `count` fragments' text (`getCharSequence(mainTextOnly)` for a renderer whose
    /// main text is those fragments).
    pub fn main_text(&self, count: usize) -> String {
        self.fragments.iter().take(count).map(|fragment| fragment.text.as_ref()).collect()
    }

    /// Only the first `count` fragments.
    pub fn first_fragments(mut self, count: usize) -> Self {
        self.fragments.truncate(count);
        self
    }

    pub fn append_all(mut self, fragments: impl IntoIterator<Item = Fragment>) -> Self {
        self.fragments.extend(fragments);
        self
    }

    /// Where the text starts in the cell.
    pub fn text_x(has_icon: bool) -> f32 {
        Self::text_x_after(IPAD_LEFT, has_icon.then_some(ICON_SIZE), ICON_TEXT_GAP)
    }

    fn text_x_after(ipad: f32, icon: Option<f32>, gap: f32) -> f32 {
        ipad + icon.map_or(0., |icon| icon + gap) + TEXT_BORDER
    }

    /// Where the text starts in this cell.
    pub fn text_left(&self) -> f32 {
        let icons = [self.bookmark.as_ref().map(|_| ICON_SIZE), self.icon.as_ref().map(|_| self.icon_size.0)];
        let icon = self.icon_slot.or(icons.into_iter().flatten().reduce(|bookmark, icon| bookmark + icon));
        Self::text_x_after(self.ipad.0, icon, self.icon_gap) + self.border
    }

    /// The cell's preferred height (`SimpleColoredComponent.computePreferredHeight`) without an
    /// icon: the ipad's top and bottom, and the text inside its border, at least as tall as an
    /// icon (`getMinHeight`).
    pub fn preferred_height(cx: &App) -> f32 {
        Self::preferred_height_in(&CellFont::label(cx.theme().ui_font_size, cx), cx)
    }

    /// The preferred height of a cell with a font of its own.
    pub fn preferred_height_in(font: &CellFont, cx: &App) -> f32 {
        let metrics = font.metrics(FontWeight::NORMAL, cx);
        2. * IPAD_TOP + (metrics.height as f32).max(ICON_SIZE) + 2. * TEXT_BORDER
    }

    /// The cell's preferred width (`SimpleColoredComponent.computePreferredSize`): the ipad, the
    /// icon and its gap, the text inside its border, and the ipad again.
    pub fn preferred_width(&self, window: &Window, cx: &App) -> f32 {
        (self.text_left() + fragments_width_in(&self.fragments, &self.cell_font(cx), window) + TEXT_BORDER + self.ipad.1 + self.border)
            .ceil()
    }
}

impl RenderOnce for ColoredCell {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let font = self.cell_font(cx);
        let metrics = font.metrics(FontWeight::NORMAL, cx);
        let (top, inner) = (self.insets.0, self.height - self.insets.0 - self.insets.1);
        let baseline = top as i32 + metrics.colored_component_baseline(inner as i32);
        let text_x = self.text_left();
        let (icon_width, icon_height) = self.icon_size;
        let icon_x = self.ipad.0 + self.icon_slot.map_or(0., |slot| ((slot - icon_width) / 2.).trunc());
        let y_of = |height: f32| top + ((inner as i32 - height as i32) / 2) as f32;
        let icon_y = y_of(icon_height);
        let after_bookmark = if self.bookmark.is_some() { ICON_SIZE } else { 0. };
        // `doPaintText` draws the plain fragments first, then in a second pass each search match's
        // highlight and its text over it (`JBColor(Gray._50, Gray._0)`), the highlight covering
        // the edges of the glyphs around it. Each pass lays every fragment out, the other pass's
        // ones transparent.
        let match_color = if theme.is_dark() { gpui::black() } else { gpui::rgb(0x323232).into() };
        let transparent = gpui::transparent_black();
        let (mut highlights, mut links) = (Vec::new(), Vec::new());
        let mut x = text_x;
        for (index, fragment) in self.fragments.iter().enumerate() {
            let width = fragments_width_in(std::slice::from_ref(fragment), &font, window);
            if let Some(FragmentLink { click, hover }) = fragment.link.clone() {
                // `findFragmentAt`: over the whole height.
                let area = div().id(("link", index)).absolute().top_0().bottom_0().left(px(x)).w(px(width)).cursor_pointer();
                links.push(
                    area.on_click(move |_, window, cx| click(window, cx))
                        .when_some(hover, |area, hover| area.on_hover(move |over, window, cx| hover(*over, window, cx))),
                );
            }
            if fragment.search_match {
                highlights.extend(search_match(x, x + width, self.height as i32, window.scale_factor(), cx));
            }
            x += width;
        }
        let pass = |matches: bool| -> Vec<Fragment> {
            self.fragments
                .iter()
                .map(|fragment| {
                    let (color, wave) = match (fragment.search_match, matches) {
                        (true, true) => (match_color, fragment.wave),
                        (false, false) => (fragment.color, fragment.wave),
                        _ => (transparent, None),
                    };
                    Fragment { color, wave, ..fragment.clone() }
                })
                .collect()
        };
        let second_pass = (!highlights.is_empty()).then(|| pass(true));
        let first_pass = if second_pass.is_some() { pass(false) } else { self.fragments.clone() };
        let place =
            |text: gpui::Div| text.absolute().left(px(text_x)).top(metrics.top_for_baseline(baseline)).line_height(metrics.line_height());
        div()
            .relative()
            .size_full()
            .children(self.icon_background.filter(|_| self.icon.is_some()).map(|color| {
                let width = icon_width + self.ipad.0 + self.icon_gap;
                div().absolute().left_0().top_0().w(px(width)).h_full().bg(color)
            }))
            .children(self.bookmark.map(|icon| div().absolute().left(px(icon_x)).top(px(y_of(ICON_SIZE))).child(icon)))
            .children(
                self.icon
                    .map(|path| match self.icon_stroke {
                        Some(color) => icon(path).stroke(color),
                        None => icon(path),
                    })
                    .into_iter()
                    .chain(self.icon_layer.map(icon))
                    .map(|icon| icon.area(px(icon_width), px(icon_height)))
                    .map(|icon| div().absolute().left(px(icon_x + after_bookmark)).top(px(icon_y)).child(icon)),
            )
            .child(place(fragments_in(first_pass, text_x, &font, window, cx)))
            .children(highlights)
            .children(second_pass.map(|second| place(fragments_in(second, text_x, &font, window, cx))))
            .children(links)
    }
}

/// `UIUtil.getSearchMatchGradientStartColor`.
pub fn search_match_start(cx: &App) -> Hsla {
    cx.theme().color_chain(&["SearchMatch.startBackground", "SearchMatch.startColor"], 0xFFEAA2)
}

/// `UIUtil.drawSearchMatch` from `start` to `end` in a component `height` tall: on a HiDPI screen
/// a rounded box 2 in from the top and bottom; otherwise a box from 3 down, and where it is wider
/// than 4, its ends drawn a pixel out and shaded, and its top and bottom rows shaded.
pub fn search_match(start: f32, end: f32, height: i32, scale: f32, cx: &App) -> Vec<gpui::AnyElement> {
    use gpui::IntoElement as _;
    // The gradient runs from `SearchMatch.startBackground` to `endBackground`, which the themes
    // set alike.
    let color = search_match_start(cx);
    let block = |x: f32, y: f32, w: f32, h: f32, color: Hsla| {
        div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)).bg(color).into_any_element()
    };
    if scale > 1. {
        // `RoundRectangle2D` with an arc of 5, filled as Java2D fills it.
        let (width, box_height) = (end - start, (height - 4) as f32);
        return vec![
            div()
                .absolute()
                .left(px(start))
                .top(px(2.))
                .w(px(width))
                .h(px(box_height))
                .child(
                    gpui::canvas(
                        |_, _, _| {},
                        move |bounds, _, window, cx| {
                            let origin = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
                            let shape = crate::java2d::round_rectangle(origin.0, origin.1, width, box_height, 5., 5.);
                            let paint =
                                crate::java2d::Paint { fill: Some(color), stroke: None, normalize: crate::java2d::StrokeControl::Pure };
                            // The clip whole pixels around the box, which can start inside one.
                            let clip = gpui::Bounds::new(
                                gpui::point(px(origin.0.floor()), px(origin.1.floor())),
                                gpui::size(px(width.ceil() + 2.), px(box_height.ceil() + 2.)),
                            );
                            crate::java2d::paint_path(&shape, paint, clip, window, cx);
                        },
                    )
                    .size_full(),
                )
                .into_any_element(),
        ];
    }
    let (start_x, end_x) = (start as i32 as f32, end as i32 as f32);
    let h = height as f32;
    let mut parts = vec![block(start_x, 3., end_x - start_x, h - 5., color)];
    if end - start > 4. {
        let shade = gpui::Rgba { r: 100. / 255., g: 100. / 255., b: 100. / 255., a: 50. / 255. }.into();
        for x in [start_x - 1., end_x] {
            // `LinePainter2D.paint` from 4 to `height - 4`, both ends drawn.
            parts.push(block(x, 4., 1., h - 7., color));
            parts.push(block(x, 4., 1., h - 7., shade));
        }
        for y in [3., h - 3.] {
            parts.push(block(start_x, y, end_x - start_x, 1., shade));
        }
    }
    parts
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui::{Context, Modifiers, Render, TestAppContext, point};

    use super::*;

    struct Linked(Rc<Cell<usize>>);

    impl Render for Linked {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let clicks = self.0.clone();
            let link = FragmentLink::new(move |_, _| clicks.set(clicks.get() + 1));
            let cell = ColoredCell::new(20.).append(Fragment::new("Files: ", gpui::black()));
            div().w(px(200.)).h(px(20.)).child(cell.append(Fragment::new("browse", gpui::black()).link(link)))
        }
    }

    #[gpui::test]
    fn a_click_on_a_fragment_follows_its_link(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let clicks = Rc::new(Cell::new(0));
        let (_, mut cx) = cx.add_window_view(|_, _| Linked(clicks.clone()));
        let cx = &mut cx;
        cx.run_until_parked_with_frame();
        let start =
            cx.update(|window, cx| IPAD_LEFT + TEXT_BORDER + fragments_width(&[Fragment::new("Files: ", gpui::black())], window, cx));
        for (x, expected) in [(start - 1., 0), (start + 1., 1), (199., 1)] {
            cx.simulate_click(point(px(x), px(18.)), Modifiers::default());
            assert_eq!(clicks.get(), expected, "at {x}");
        }
    }
}
