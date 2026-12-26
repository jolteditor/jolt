// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/features/inlayHint/LspInlayHintRendering.kt
// - platform/lsp-impl/src/impl/features/inlayCommon/LspInlayApplier.kt
// - platform/lsp/src/api/customization/LspInlayHintCustomizer.kt
// - platform/lsp-impl/src/impl/features/inlayHintColor/LspColorInlayRendering.kt
// - platform/lang-impl/src/com/intellij/codeInsight/hints/presentation/PresentationFactory.kt
// - platform/lang-impl/src/com/intellij/codeInsight/hints/presentation/ScaleAwarePresentationFactory.kt
// - platform/lang-impl/src/com/intellij/codeInsight/hints/presentation/InlayTextMetrics.kt
// - platform/lang-impl/src/com/intellij/codeInsight/hints/presentation/RoundWithBackgroundPresentation.kt
// - platform/lang-impl/src/com/intellij/codeInsight/hints/presentation/TextInlayPresentation.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/InlayModelImpl.java
// - platform/util/ui/src/com/intellij/util/ui/ColorIcon.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/CaretImpl.java (`moveCaretRelatively`, `onInlayAdded`, `onInlayRemoved`)

//! Hints between the characters of the text, such as types that aren't written. They are no part of the text: a line
//! shown has gaps for them, which the caret stops on both sides of.

use std::ops::Range;

use gpui::Modifiers;
use jolt_ui::documentation_pane::Documentation;
use jolt_ui::java2d::{self, Paint, Stroke, StrokeControl};
use jolt_ui::popup_menu::ActionClicks;
use jolt_ui::text_metrics::java_string_width;

use super::*;

/// `LspInlayHintSupport.getMaxInlayHintChars`, for all of a hint's parts together.
const MAX_CHARS: usize = 42;
const ELLIPSIS: &str = "...";
/// `INLAY_HINT_PADDING`: the space around a hint, on the sides that have it.
const PADDING: f32 = 4.;
/// `PresentationFactory.roundWithBackground`: the insets at the sides and half the arc.
const INSET: f32 = 7.;
const RADIUS: f32 = 4.;
/// `RoundWithBackgroundPresentation.backgroundAlpha`.
const BACKGROUND_ALPHA: f32 = 0.55;
/// `smallText`: the insets above and under the text.
const TEXT_INSET: i32 = 1;
/// `LspInlayApplier.BULK_THRESHOLD`: more changes at once leave the caret alone.
const BULK_THRESHOLD: usize = 100;

/// The [`InlayHint::id`] of the text about filtering commands, which is no one's.
const FILTER_HINT: usize = usize::MAX - 1;
/// `HintRenderer.paintHint` and `EditorLineStripeTextRenderer.paint`: where its text starts.
const FILTER_TEXT_LEFT: f32 = 7. - 5.;

/// `ICON_SIZE`, `ICON_PADDING` and `ICON_ARC`: a color's square, the space on its sides and its corners' arc, at the
/// system font's size.
const SWATCH_SIZE: f32 = 12.;
const SWATCH_PADDING: f32 = 2.;
const SWATCH_ARC: f32 = 4.;

/// A hint before the character at `offset`.
#[derive(Debug, Clone, PartialEq)]
pub struct InlayHint {
    pub offset: usize,
    pub parts: Vec<SharedString>,
    /// Whether there is space before and after it.
    pub padding: (bool, bool),
    /// What the provider knows it by.
    pub id: usize,
    /// The color that it shows instead of its parts: its red, green, blue and alpha.
    pub color: Option<[u8; 4]>,
    /// The key of its look as a parameter's hint (`HintRenderer`).
    pub key: Option<&'static str>,
}

/// Finds the colors written in the file and their offsets, in the text's order, if there is anyone to ask; none if they can't be told
/// now.
pub type ColorProvider = Rc<dyn Fn(&mut App) -> Option<gpui::Task<Option<Vec<(usize, [u8; 4])>>>>>;

/// What an inlay is, in the order of those at one place.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Text,
    Color,
    Filter,
}

impl InlayHint {
    fn kind(&self) -> Kind {
        match self {
            Self { color: Some(_), .. } => Kind::Color,
            Self { id: FILTER_HINT, .. } => Kind::Filter,
            _ => Kind::Text,
        }
    }
}

/// `getColorTooltip`.
fn color_text([red, green, blue, alpha]: [u8; 4]) -> String {
    let percent = match alpha {
        0 => " / 0".to_owned(),
        255 => String::new(),
        _ => format!(" / {}%", (f32::from(alpha) * 100. / 255.).round()),
    };
    let hex = if alpha == 255 { String::new() } else { format!("{alpha:02x}") };
    format!("rgb({red} {green} {blue}{percent})\n#{red:02x}{green:02x}{blue:02x}{hex}")
}

/// `ScaleAwarePresentationFactory`: a color's square and the space on each of its sides, by the font's size.
fn swatch(font_size: f32) -> (f32, f32) {
    let scaled = |size: f32| (size * font_size / jolt_ui::fonts::SYSTEM_FONT_SIZE).round();
    (scaled(SWATCH_SIZE), scaled(SWATCH_PADDING))
}

/// Knows the hints in the file.
pub trait InlayHintProvider {
    /// The hints in the text's order; none if they can't be told now. None at all if there is no one to ask.
    fn hints(&self, cx: &mut App) -> Option<gpui::Task<Option<Vec<InlayHint>>>>;
    /// What to show for a part of a hint, or for all of it.
    fn tooltip(&self, id: usize, part: Option<usize>, cx: &mut App) -> Option<gpui::Task<Option<Documentation>>>;
    /// Whether a part of a hint leads somewhere, as far as is known.
    fn leads(&self, id: usize, part: usize, cx: &App) -> bool;
    /// Goes to where a part of a hint leads.
    fn open(&self, id: usize, part: usize, window: &mut Window, cx: &mut App);
}

#[derive(Default)]
pub(super) struct InlayHints {
    provider: Option<Rc<dyn InlayHintProvider>>,
    hints: Rc<Vec<InlayHint>>,
    widths: std::cell::RefCell<Option<(gpui::Font, Pixels, Rc<Vec<f32>>)>>,
    asking: asking::Asking,
    colors: Option<ColorProvider>,
    asking_colors: asking::Asking,
    /// How many of the hints at the caret's place are before it (`myVisualColumnAdjustment`).
    past: Option<(Position, usize)>,
    /// The hint under the mouse and the part of it.
    hovered: Option<(usize, Option<usize>)>,
    /// The part under the mouse shown as a link.
    link: Option<(usize, usize)>,
}

/// The parts of a hint as shown, and the place among its parts of each: none for the ellipsis of a cut one.
fn shown_parts(hint: &InlayHint) -> Vec<(SharedString, Option<usize>)> {
    let count = |text: &str| text.encode_utf16().count();
    if let [only] = &hint.parts[..] {
        return match count(only) > MAX_CHARS {
            true => vec![(format!("{}{ELLIPSIS}", only.chars().take(MAX_CHARS).collect::<String>()).into(), Some(0))],
            false => vec![(only.clone(), Some(0))],
        };
    }
    let mut length = 0;
    let mut shown = Vec::new();
    for (index, part) in hint.parts.iter().enumerate() {
        length += count(part);
        if length > MAX_CHARS {
            shown.push((ELLIPSIS.into(), None));
            break;
        }
        shown.push((part.clone(), Some(index)));
    }
    shown
}

/// The hints at a place, by their numbers.
fn at(hints: &[InlayHint], offset: usize) -> Range<usize> {
    hints.partition_point(|hint| hint.offset < offset)..hints.partition_point(|hint| hint.offset <= offset)
}

/// Moves the hints with a change of the text (`RangeMarkerImpl` of an empty range). `past` are those before the caret at
/// the place of an insertion, if it is made there: the others stay after what is typed.
fn follow(hints: &mut Vec<InlayHint>, start: usize, end: usize, inserted: usize, past: Option<usize>) {
    let first = at(hints, start);
    let kept_before = past.filter(|_| start == end).map_or(first.end, |past| (first.start + past).min(first.end));
    let mut index = 0;
    hints.retain_mut(|hint| {
        let number = index;
        index += 1;
        if number < kept_before {
            return true;
        }
        if start < hint.offset && hint.offset < end {
            return false;
        }
        hint.offset = hint.offset - (end - start) + inserted;
        true
    });
}

/// A hint in a line shown: before which column, and how wide it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Gap {
    pub column: usize,
    pub width: f32,
    /// Which hint it is.
    pub hint: usize,
}

/// What moves a shown line's text: its hints, by column, and in a wrapped row after which column the text starts and where.
#[derive(Clone, Default)]
pub(super) struct Gaps {
    pub hints: Vec<Gap>,
    pub text_start: Option<(usize, f32)>,
}

impl std::ops::Deref for Gaps {
    type Target = [Gap];
    fn deref(&self) -> &[Gap] {
        &self.hints
    }
}

/// The hints of a text and their widths.
#[derive(Clone, Default)]
pub(super) struct ShownHints {
    pub hints: Rc<Vec<InlayHint>>,
    widths: Rc<Vec<f32>>,
}

impl ShownHints {
    /// The hints in a line of `shown`, which is `source` or what `view` shows of it.
    pub fn gaps(&self, line: usize, source: &Document, shown: &Document, view: Option<&projection::Projection>) -> Gaps {
        let text_start = view.filter(|_| line < shown.line_count()).and_then(|view| view.text_start(line));
        // Only a part of a long line is laid out.
        if self.hints.is_empty() || line >= shown.line_count() || shown.line_len(line) > LONG_LINE {
            return Gaps { hints: Vec::new(), text_start };
        }
        let start = shown.char_index(line, 0);
        let range = start..start + shown.line_len(line);
        let known = view.map_or(range.clone(), |view| view.source_range(range));
        let first = self.hints.partition_point(|hint| hint.offset < known.start);
        let hints = self.hints.iter().zip(&*self.widths).enumerate().skip(first);
        let hints = hints.take_while(|(_, (hint, _))| hint.offset <= known.end);
        let gaps = hints.filter_map(|(number, (hint, width))| {
            let (line_of, column) = source.position_of(hint.offset);
            let place = Position { line: line_of, column };
            let shown = view.map_or(place, |view| view.visual(place));
            // One in folded text isn't shown.
            let folded = view.is_some_and(|view| view.logical(shown) != place);
            (shown.line == line && !folded).then_some(Gap { column: shown.column, width: *width, hint: number })
        });
        Gaps { hints: gaps.collect(), text_start }
    }
}

/// How hints are drawn: `InlayTextMetricsStorage` for small text.
#[derive(Clone)]
pub(super) struct HintStyle {
    font: gpui::Font,
    size: Pixels,
    /// The text's box and its baseline in it (`fontHeight`, `fontBaseline`).
    height: i32,
    baseline: i32,
    metrics: FontMetrics,
    color: Hsla,
    background: Option<Hsla>,
    link_color: Hsla,
    /// `InlineCompletionFontUtils.color`, and the line's ascent, for the text about filtering commands.
    suggestion: Hsla,
    line_ascent: i32,
    /// A color's square, the space beside it and its border's color (`LspColorIcon`).
    swatch: (f32, f32),
    swatch_border: Hsla,
    /// The hint's part shown as a link.
    pub link: Option<(usize, usize)>,
    /// For a parameter's hint (`HintRenderer`): the scheme, how high its letters are, and the key of those with a frame and its
    /// color.
    scheme: Arc<jolt_theme::EditorColorsScheme>,
    letters: i32,
    framed: Option<(String, Hsla)>,
}

/// `HintRenderer.paintHint`: the space around the background, and its arc.
const PARAMETER_SIDE: f32 = 2.;
const PARAMETER_ARC: f32 = 8.;
/// `calcHintTextWidth`'s 14, half on each side.
const PARAMETER_TEXT_LEFT: f32 = 7.;

impl HintStyle {
    /// Lenses have it too (`CodeVisionThemeInfoProvider.font`).
    pub fn font(editor: &Editor, cx: &App) -> (gpui::Font, Pixels) {
        let size = (f32::from(editor.font_size(cx)) - 1.).max(1.);
        let theme = cx.theme();
        let of_editor = EditorSettings::get(cx).editor_font_in_hints;
        (if of_editor { theme.editor_font() } else { jolt_ui::fonts::ui_font(&theme.ui_font_family) }, px(size))
    }

    pub fn new(editor: &Editor, cx: &App) -> Self {
        let (font, size) = Self::font(editor, cx);
        let text_system = cx.text_system();
        let id = text_system.resolve_font(&font);
        // `GlyphVector.getVisualBounds`.
        let ink = |text: &str| {
            let glyphs = text.chars().filter_map(|ch| text_system.typographic_bounds(id, size, ch).ok());
            let (bottom, top) = glyphs.fold((f32::MAX, f32::MIN), |(bottom, top), glyph| {
                let low = f32::from(glyph.origin.y);
                (bottom.min(low), top.max(low + f32::from(glyph.size.height)))
            });
            (top - bottom).max(0.).ceil() as i32
        };
        let scheme = editor.scheme(cx);
        let attributes = scheme.attributes_or_fallback("INLAY_DEFAULT");
        let color = |of: fn(&jolt_theme::TextAttributes) -> Option<jolt_theme::Color>| attributes.as_ref().and_then(|a| of(a)).map(hsla);
        let text = color(|attributes| attributes.foreground).unwrap_or_else(|| hsla(jolt_theme::Color::from_rgb(0x7a7a7a)));
        let link = scheme.attributes_or_fallback("CTRL_CLICKABLE").and_then(|attributes| attributes.foreground).map(hsla);
        Self {
            height: ink("Albpq@"),
            baseline: ink("Alb"),
            metrics: FontMetrics::new(&font.family, size, gpui::FontWeight::NORMAL, cx),
            color: text,
            background: color(|attributes| attributes.background).map(|color| Hsla { a: color.a * BACKGROUND_ALPHA, ..color }),
            link_color: link.unwrap_or(text),
            suggestion: scheme.attributes_or_fallback("INLINE_SUGGESTION").and_then(|a| a.foreground).map_or(text, hsla),
            line_ascent: editor.metrics(cx).ascent,
            swatch: swatch(editor.font_size(cx)),
            swatch_border: scheme.color("INDENT_GUIDE").map_or(text, hsla),
            link: editor.inlay_hints.link,
            letters: ink("Ap"),
            framed: editor.blinking_hints().and_then(|key| {
                let blinking = scheme.attributes_or_fallback("BLINKING_HIGHLIGHTS_ATTRIBUTES")?;
                Some((key.to_owned(), hsla(blinking.effect_color?)))
            }),
            scheme: scheme.clone(),
            font,
            size,
        }
    }

    /// Draws a hint at `x` in a line whose top is `top`.
    pub fn paint(&self, number: usize, hint: &InlayHint, x: f32, top: f32, line_height: i32, window: &mut Window, cx: &mut App) {
        if let Some([red, green, blue, alpha]) = hint.color {
            let (size, padding) = self.swatch;
            let (left, top) = (x.trunc() + padding, top + ((line_height - size as i32) / 2) as f32);
            let shape = java2d::round_rectangle(left, top, size, size, SWATCH_ARC, SWATCH_ARC);
            let color = u32::from_be_bytes([red, green, blue, alpha]);
            let paint = Paint {
                fill: Some(gpui::rgba(color).into()),
                stroke: Some(Stroke::new(self.swatch_border, 1.)),
                // `GraphicsUtil.setupAAPainting`.
                normalize: StrokeControl::Normalize,
            };
            let clip = Bounds::new(point(px(left - 1.), px(top - 1.)), gpui::size(px(size + 2.), px(size + 2.)));
            return java2d::paint_path(&shape, paint, clip, window, cx);
        }
        if let Some(key) = hint.key {
            return self.paint_parameter(key, hint, x.trunc(), top, line_height, window, cx);
        }
        if hint.id == FILTER_HINT {
            // `HintRenderer.paintHint`.
            let (ascent, descent) = (self.metrics.ascent, self.metrics.descent);
            let baseline = top as i32 + self.line_ascent.max((line_height + ascent - descent) / 2) - 1;
            let text = hint.parts.concat();
            let run = TextRun {
                len: text.len(),
                font: self.font.clone(),
                color: self.suggestion,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let shaped = window.text_system().shape_line(text.into(), self.size, &[run], None);
            let origin = point(px(x.trunc() + FILTER_TEXT_LEFT), self.metrics.top_for_baseline(baseline));
            shaped.paint(origin, self.metrics.line_height(), TextAlign::Left, None, window, cx).ok();
            return;
        }
        let left = x.trunc() + if hint.padding.0 { PADDING } else { 0. };
        // `offsetFromTop`, from the text's height without the insets.
        let top = top as i32 + (line_height - self.height) / 2;
        let parts: Vec<_> = shown_parts(hint)
            .into_iter()
            .map(|(text, part)| {
                let width = f32::from(java_string_width(&text, &self.font, self.size, window));
                (text, part, width)
            })
            .collect();
        let width = 2. * INSET + parts.iter().map(|part| part.2).sum::<f32>();
        if let Some(background) = self.background {
            let bounds = Bounds::new(point(px(left), px(top as f32)), size(px(width), px((self.height + 2 * TEXT_INSET) as f32)));
            window.paint_quad(fill(bounds, background).corner_radii(px(RADIUS)));
        }
        let mut x = left + INSET;
        for (text, part, width) in parts {
            let color = if part.is_some_and(|part| self.link == Some((number, part))) { self.link_color } else { self.color };
            let run =
                TextRun { len: text.len(), font: self.font.clone(), color, background_color: None, underline: None, strikethrough: None };
            let shaped = window.text_system().shape_line(text, self.size, &[run], None);
            let origin = point(px(x), self.metrics.top_for_baseline(top + TEXT_INSET + self.baseline));
            shaped.paint(origin, self.metrics.line_height(), TextAlign::Left, None, window, cx).ok();
            x += width;
        }
    }
}

/// `HintRenderer.isInsufficientContrast` for a hint whose own background is under it.
fn blends_in(attributes: &jolt_theme::TextAttributes) -> bool {
    let gray = |color: jolt_theme::Color| 0.30 * f64::from(color.r) + 0.59 * f64::from(color.g) + 0.11 * f64::from(color.b);
    attributes.background.zip(attributes.foreground).is_some_and(|(background, text)| (gray(background) - gray(text)).abs() < 10.)
}

impl HintStyle {
    /// `HintRenderer.paintHint`, with the frame of a blinking one (`RendererWrapper`).
    #[allow(clippy::too_many_arguments)]
    fn paint_parameter(&self, key: &str, hint: &InlayHint, x: f32, top: f32, line_height: i32, window: &mut Window, cx: &mut App) {
        let text: SharedString = hint.parts.concat().into();
        let width = f32::from(java_string_width(&text, &self.font, self.size, window)) + 2. * PARAMETER_TEXT_LEFT;
        let attributes = self.scheme.attributes_or_fallback(key);
        if let Some(attributes) = attributes {
            let gap = if line_height < self.letters + 2 { 1. } else { 2. };
            if let Some(background) = attributes.background.map(hsla) {
                let alpha = if blends_in(attributes) { 1. } else { BACKGROUND_ALPHA };
                let shape = java2d::round_rectangle(
                    x + PARAMETER_SIDE,
                    top + gap,
                    width - 2. * PARAMETER_SIDE,
                    line_height as f32 - 2. * gap,
                    PARAMETER_ARC,
                    PARAMETER_ARC,
                );
                let color = Hsla { a: background.a * alpha, ..background };
                let paint = Paint { fill: Some(color), stroke: None, normalize: StrokeControl::Normalize };
                let clip = Bounds::new(point(px(x), px(top)), gpui::size(px(width), px(line_height as f32)));
                java2d::paint_path(&shape, paint, clip, window, cx);
            }
            if let Some(color) = attributes.foreground.map(hsla) {
                let (ascent, descent) = (self.metrics.ascent, self.metrics.descent);
                let baseline = top as i32 + self.line_ascent.max((line_height + ascent - descent) / 2) - 1;
                let run = TextRun {
                    len: text.len(),
                    font: self.font.clone(),
                    color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let shaped = window.text_system().shape_line(text, self.size, &[run], None);
                let origin = point(px(x + PARAMETER_TEXT_LEFT), self.metrics.top_for_baseline(baseline));
                shaped.paint(origin, self.metrics.line_height(), TextAlign::Left, None, window, cx).ok();
            }
        }
        if let Some((_, color)) = self.framed.as_ref().filter(|(framed, _)| framed == key) {
            // `drawRect`: one pixel more on the right and at the bottom.
            let place = Bounds::new(point(px(x), px(top)), gpui::size(px(width + 1.), px(line_height as f32 + 1.)));
            window.paint_quad(gpui::outline(place, *color, gpui::BorderStyle::Solid));
        }
    }
}

impl Editor {
    pub fn set_inlay_hint_provider(&mut self, provider: Option<Rc<dyn InlayHintProvider>>) {
        self.inlay_hints = InlayHints { provider, colors: self.inlay_hints.colors.take(), ..InlayHints::default() };
        self.layout.forget();
    }

    pub fn set_color_provider(&mut self, provider: Option<ColorProvider>) {
        self.inlay_hints.colors = provider;
        self.inlay_hints.asking_colors.stop();
    }

    /// Asks for the colors again though the text is the same.
    pub fn refresh_colors(&mut self, cx: &mut Context<Self>) {
        self.inlay_hints.asking_colors.restart();
        cx.notify();
    }

    /// Asks again though the text is the same.
    pub fn refresh_inlay_hints(&mut self, cx: &mut Context<Self>) {
        self.inlay_hints.asking.restart();
        cx.notify();
    }

    /// For the debug port: each hint's offset and text, then how many of those at the caret are before it.
    /// With `shown`, shows those instead.
    pub fn debug_inlay_hints(&mut self, shown: &str, cx: &mut Context<Self>) -> String {
        if !shown.is_empty() {
            let parse = |hint: &str| {
                let mut fields = hint.splitn(4, ' ');
                let mut next = || fields.next().unwrap_or_default();
                let (offset, left, right, text) = (next(), next(), next(), next());
                let padding = (left != "0", right != "0");
                Some(InlayHint {
                    offset: offset.parse().ok()?,
                    parts: vec![text.to_owned().into()],
                    padding,
                    key: None,
                    id: usize::MAX,
                    color: None,
                })
            };
            self.show_inlay_hints(shown.split(';').filter_map(parse).collect(), cx);
        }
        let text = |hint: &InlayHint| hint.color.map_or_else(|| hint.parts.concat(), color_text);
        let hints = self.inlay_hints.hints.iter().map(|hint| format!("{} {:?}", hint.offset, text(hint)));
        format!("{}; past={}", hints.collect::<Vec<_>>().join(", "), self.past_hints())
    }

    /// The hints shown.
    pub fn inlay_hints(&self) -> &[InlayHint] {
        &self.inlay_hints.hints
    }

    pub(super) fn take_inlay_hints(&mut self, source: &Self) {
        self.inlay_hints.hints = source.inlay_hints.hints.clone();
        self.inlay_hints.widths.take();
        self.inlay_hints.past = None;
    }

    /// The hints and their widths, for laying lines out.
    pub(super) fn shown_hints(&self, cx: &App) -> ShownHints {
        let hints = self.inlay_hints.hints.clone();
        // A rectangle's columns are those of the text.
        if hints.is_empty() || self.column_mode {
            return ShownHints::default();
        }
        let (font, size) = HintStyle::font(self, cx);
        let mut known = self.inlay_hints.widths.borrow_mut();
        if let Some((known_font, known_size, widths)) = &*known
            && (known_font, *known_size) == (&font, size)
        {
            return ShownHints { hints, widths: widths.clone() };
        }
        let (square, space) = swatch(self.font_size(cx));
        let width = |hint: &InlayHint| {
            if hint.color.is_some() {
                return square + 2. * space;
            }
            if hint.key.is_some() {
                return f32::from(java_string_width(&hint.parts.concat(), &font, size, cx)) + 2. * PARAMETER_TEXT_LEFT;
            }
            let text: f32 = shown_parts(hint).iter().map(|(text, _)| f32::from(java_string_width(text, &font, size, cx))).sum();
            let padding = [hint.padding.0, hint.padding.1].map(|has| if has { PADDING } else { 0. });
            text + 2. * INSET + padding[0] + padding[1]
        };
        let widths: Rc<Vec<f32>> = Rc::new(hints.iter().map(width).collect());
        *known = Some((font, size, widths.clone()));
        ShownHints { hints, widths }
    }

    /// The hints' places and widths in columns, for wrapping lines.
    pub(super) fn hint_columns(&self, cx: &App) -> Vec<projection::Hint> {
        let shown = self.shown_hints(cx);
        let space = self.metrics(cx).space_width;
        shown.hints.iter().zip(&*shown.widths).map(|(hint, width)| (hint.offset, (width / space).ceil() as usize)).collect()
    }

    /// The hints in a line shown.
    pub(super) fn gaps(&self, line: usize, cx: &App) -> Gaps {
        let hints = self.shown_hints(cx);
        let view = self.projection(cx);
        hints.gaps(line, &self.document, view.as_ref().map_or(&self.document, |view| &view.doc), view.as_deref())
    }

    /// How much the hints before a place shown move it to the right, not counting those right at it.
    pub(super) fn hints_width_before(&self, shown: Position, cx: &App) -> f32 {
        self.gaps(shown.line, cx).iter().filter(|gap| gap.column < shown.column).map(|gap| gap.width).sum()
    }

    /// How many of the hints at the caret's place are before it.
    pub(super) fn past_hints(&self) -> usize {
        self.inlay_hints.past.filter(|(caret, _)| *caret == self.caret).map_or(0, |(_, past)| past)
    }

    pub(super) fn set_past_hints(&mut self, past: usize) {
        self.inlay_hints.past = (past > 0).then_some((self.caret, past));
    }

    fn hints_at_caret(&self) -> usize {
        if self.column_mode { 0 } else { at(&self.inlay_hints.hints, self.caret_offset()).len() }
    }

    /// Puts the caret after the hints at its place.
    pub(super) fn go_past_hints(&mut self) {
        self.set_past_hints(self.hints_at_caret());
    }

    /// `moveCaretRelatively` beside a hint, each of which is as a character of its own. Whether the caret moved so.
    pub(super) fn cross_hint(&mut self, right: bool, cx: &mut Context<Self>) -> bool {
        let (past, count) = (self.past_hints(), self.hints_at_caret());
        let past = match right {
            true if past < count => past + 1,
            false if past > 0 => past - 1,
            _ => return false,
        };
        self.anchor = None;
        self.move_caret(self.caret, cx);
        self.preferred_column = None;
        self.set_past_hints(past);
        cx.notify();
        true
    }

    /// `moveCaretRelatively` by rows in a text with hints, which keeps the caret at one x (`myDesiredX`) rather than in one
    /// column. Whether it did.
    pub(super) fn move_by_rows(&mut self, action: &str, page: usize, extend: bool, window: &Window, cx: &mut Context<Self>) -> bool {
        if self.inlay_hints.hints.is_empty() || self.column_mode {
            return false;
        }
        let view = self.projection(cx);
        let shown = self.shown_caret(view.as_deref());
        let (bounds, _) = self.painted.get();
        let left = |this: &Self, cx: &App| this.text_left(bounds, &this.gutter(cx), cx) - this.scroll.x;
        let known = self.preferred_x.filter(|_| self.preferred_column.is_some());
        let x = known.unwrap_or_else(|| {
            let gaps = self.gaps(shown.line, cx).hints.into_iter().filter(|gap| gap.column == shown.column);
            let hints: f32 = gaps.take(self.past_hints()).map(|gap| gap.width).sum();
            self.x_of(shown, window, cx) - left(self, cx) + px(hints)
        });
        let (paged, up) = (action.contains("Page"), action.ends_with("Up"));
        if paged {
            self.scroll_page(!up, cx);
        }
        let distance = if paged { page } else { 1 };
        let last = view.as_ref().map_or(&self.document, |view| &view.doc).line_count() - 1;
        let target = match &view {
            Some(view) => view.row_from(shown.line, up, paged.then_some(page)),
            None if up => shown.line.checked_sub(distance),
            None => Some(shown.line + distance).filter(|row| *row <= last),
        };
        let (to, past) = match target {
            Some(row) => {
                let document = view.as_ref().map_or(&self.document, |view| &view.doc);
                let (font, size) = self.font(cx);
                let (column, past) = column_for_x(document, row, x, &self.metrics(cx), font, size, self.gaps(row, cx), window);
                (Position { line: row, column }, past)
            }
            None if up => (Position::default(), 0),
            None => {
                let document = view.as_ref().map_or(&self.document, |view| &view.doc);
                (Position { line: last, column: document.line_len(last) }, usize::MAX)
            }
        };
        match &view {
            Some(view) => self.set_shown_caret(view, to, extend, cx),
            None => self.set_caret(to, extend, cx),
        }
        self.set_past_hints(past.min(self.hints_at_caret()));
        self.preferred_column = Some(to.column);
        self.preferred_x = Some(x);
        true
    }

    /// Moves the hints with a change of the text; before the caret moves.
    pub(super) fn move_inlay_hints(&mut self, start: usize, end: usize, inserted: usize) {
        if self.inlay_hints.hints.is_empty() {
            return;
        }
        let past = (self.caret_offset() == start && !self.column_mode).then(|| self.past_hints());
        follow(Rc::make_mut(&mut self.inlay_hints.hints), start, end, inserted, past);
        self.inlay_hints.widths.take();
        self.inlay_hints.link = None;
    }

    /// `CaretImpl`'s side of the hints after a deletion: `before` is how many there were at its start, and `after` at its end.
    pub(super) fn side_after_deletion(&mut self, before: usize, after: usize) {
        self.set_past_hints(if after == 0 { self.hints_at_caret() } else { before });
    }

    /// How many hints are at an offset.
    pub(super) fn count_hints(&self, offset: usize) -> usize {
        at(&self.inlay_hints.hints, offset).len()
    }

    fn are_hints_shown(&self, cx: &App) -> bool {
        cx.try_global::<crate::GeneralSettings>().is_none_or(|settings| settings.inlay_hints)
    }

    /// Shows the text about filtering commands after the caret.
    pub(super) fn add_filter_hint(&mut self, offset: usize, text: SharedString, cx: &mut Context<Self>) {
        let mut hints = self.inlay_hints.hints.to_vec();
        hints.insert(
            at(&hints, offset).end,
            InlayHint { offset, parts: vec![text], padding: (false, false), id: FILTER_HINT, color: None, key: None },
        );
        let past = self.past_hints();
        self.replace_hints(hints, cx);
        self.set_past_hints(past);
    }

    pub(super) fn remove_filter_hint(&mut self, cx: &mut Context<Self>) {
        if self.inlay_hints.hints.iter().any(|hint| hint.id == FILTER_HINT) {
            let others = self.inlay_hints.hints.iter().filter(|hint| hint.id != FILTER_HINT).cloned().collect();
            self.replace_hints(others, cx);
        }
    }

    pub(super) fn show_sample_hints(&mut self, hints: Vec<InlayHint>, cx: &mut Context<Self>) {
        self.replace_hints(hints, cx);
    }

    fn replace_hints(&mut self, hints: Vec<InlayHint>, cx: &mut Context<Self>) {
        self.inlay_hints.hints = Rc::new(hints);
        self.inlay_hints.widths.take();
        self.inlay_hints.link = None;
        self.layout.forget();
        cx.notify();
    }

    fn show_inlay_hints(&mut self, hints: Vec<InlayHint>, cx: &mut Context<Self>) {
        self.show_hints_of(Kind::Text, hints, cx);
    }

    /// `LspInlayApplier.applyToEditor`: replaces the hints of a kind.
    fn show_hints_of(&mut self, kind: Kind, mut hints: Vec<InlayHint>, cx: &mut Context<Self>) {
        hints.extend(self.inlay_hints.hints.iter().filter(|hint| hint.kind() != kind).cloned());
        hints.sort_by_key(|hint| (hint.offset, hint.kind()));
        let same = |a: &InlayHint, b: &InlayHint| (a.offset, &a.parts, a.padding, a.color) == (b.offset, &b.parts, b.padding, b.color);
        let known = &self.inlay_hints.hints;
        let is_same = known.len() == hints.len() && known.iter().zip(&hints).all(|(a, b)| same(a, b));
        if !is_same {
            // An added hint puts a caret at its place after it (`onInlayAdded`), unless there are many.
            let caret = self.caret_offset();
            let (old, new) = (&known[at(known, caret)], &hints[at(&hints, caret)]);
            let added = new.iter().any(|hint| !old.iter().any(|known| same(known, hint)));
            let changes = known.len().abs_diff(hints.len());
            let past = if added && changes <= BULK_THRESHOLD { new.len() } else { self.past_hints().min(new.len()) };
            self.set_past_hints(past);
        }
        match is_same {
            true => self.inlay_hints.hints = Rc::new(hints),
            false => self.replace_hints(hints, cx),
        }
    }

    /// Asks about the text shown, if it isn't the one asked about before.
    pub(super) fn watch_inlay_hints(&mut self, cx: &mut Context<Self>) {
        let Some(provider) = self.inlay_hints.provider.clone() else { return };
        if !self.are_hints_shown(cx) {
            self.inlay_hints.asking.stop();
            if self.inlay_hints.hints.iter().any(|hint| hint.kind() == Kind::Text) {
                self.show_inlay_hints(Vec::new(), cx);
            }
            return;
        }
        self.ask_about_text(|this| &mut this.inlay_hints.asking, move |cx| provider.hints(cx), Self::show_inlay_hints, cx);
    }

    /// Asks for the colors in the text shown, which show without the other hints too.
    pub(super) fn watch_colors(&mut self, cx: &mut Context<Self>) {
        let Some(provider) = self.inlay_hints.colors.clone() else { return };
        let show = |this: &mut Self, colors: Vec<(usize, [u8; 4])>, cx: &mut Context<Self>| {
            let hint = |(offset, color)| InlayHint {
                offset,
                parts: Vec::new(),
                padding: (false, false),
                id: usize::MAX,
                color: Some(color),
                key: None,
            };
            this.show_hints_of(Kind::Color, colors.into_iter().map(hint).collect(), cx);
        };
        self.ask_about_text(|this| &mut this.inlay_hints.asking_colors, move |cx| provider(cx), show, cx);
    }

    /// Whether a point in the window is in the room a hint takes in its line, which is no text (`EditorUtil.isPointOverText`).
    pub(super) fn is_over_hint(&self, at: Point<Pixels>, window: &Window, cx: &App) -> bool {
        self.find_hint(at, window, cx).is_some()
    }

    /// The hint whose text is at a point in the window, and the part of it.
    fn hint_under(&self, at: Point<Pixels>, window: &Window, cx: &App) -> Option<(usize, Option<usize>)> {
        self.find_hint(at, window, cx)?
    }

    /// The hint at a point; none within it but beside its text.
    #[allow(clippy::option_option)]
    fn find_hint(&self, at: Point<Pixels>, window: &Window, cx: &App) -> Option<Option<(usize, Option<usize>)>> {
        let (bounds, _) = self.painted.get();
        if self.inlay_hints.hints.is_empty() || !bounds.contains(&at) || at.x < self.text_left(bounds, &self.gutter(cx), cx) {
            return None;
        }
        let line_height = self.metrics(cx).line_height;
        let y = f32::from(at.y - bounds.origin.y + self.scroll.y);
        let line = (y / line_height as f32).floor() as usize;
        let gaps = self.gaps(line, cx);
        let style = HintStyle::new(self, cx);
        let top = (line as i32 * line_height + (line_height - style.height) / 2) as f32;
        let mut earlier: Option<Gap> = None;
        let mut left = 0.;
        for gap in gaps.hints {
            // Hints at one place follow each other.
            left = match earlier {
                Some(before) if before.column == gap.column => left + before.width,
                _ => f32::from(self.x_of(Position { line, column: gap.column }, window, cx)),
            };
            earlier = Some(gap);
            let hint = &self.inlay_hints.hints[gap.hint];
            let mut x = left.trunc() + if hint.padding.0 { PADDING } else { 0. } + INSET;
            let within = left <= f32::from(at.x) && f32::from(at.x) < left + gap.width;
            if !within {
                continue;
            }
            if hint.color.is_some() {
                let (size, padding) = style.swatch;
                let (left, top) = (left.trunc() + padding, (line as i32 * line_height + (line_height - size as i32) / 2) as f32);
                let is_over = (left..left + size).contains(&f32::from(at.x)) && (top..top + size).contains(&y);
                return Some(is_over.then_some((gap.hint, None)));
            }
            if y < top || y >= top + (style.height + 2 * TEXT_INSET) as f32 {
                return Some(None);
            }
            for (text, part) in shown_parts(hint) {
                let end = x + f32::from(java_string_width(&text, &style.font, style.size, window));
                if (x..end).contains(&f32::from(at.x)) {
                    return Some(Some((gap.hint, part)));
                }
                x = end;
            }
            return Some(None);
        }
        None
    }

    /// The part of a hint that a click with these keys would follow (`isControlDown`).
    fn hint_link(&self, at: Point<Pixels>, modifiers: Modifiers, window: &Window, cx: &App) -> Option<(usize, usize)> {
        let clicked = ActionClicks::actions(modifiers, MouseButton::Left, 1, cx);
        if !modifiers.modified() || !clicked.iter().any(|action| action == "GotoDeclaration") {
            return None;
        }
        let (hint, part) = self.hint_under(at, window, cx)?;
        let part = part?;
        let provider = self.inlay_hints.provider.as_ref()?;
        provider.leads(self.inlay_hints.hints[hint].id, part, cx).then_some((hint, part))
    }

    /// Whether the mouse is over a hint's part that is a link now.
    pub(super) fn is_over_hint_link(&self) -> bool {
        self.inlay_hints.link.is_some()
    }

    pub(super) fn update_hint_link(&mut self, at: Point<Pixels>, modifiers: Modifiers, window: &Window, cx: &mut Context<Self>) {
        let link = self.hint_link(at, modifiers, window, cx);
        if self.inlay_hints.link != link {
            self.inlay_hints.link = link;
            cx.notify();
        }
    }

    /// `PresentationFactory.reference`: with the keys of Go to Declaration a click follows the part under the mouse, and the
    /// middle button does without them. Whether it did.
    pub(super) fn press_hint(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let followed = if event.button == MouseButton::Middle && !event.modifiers.modified() {
            let provider = self.inlay_hints.provider.as_ref();
            let part = self.hint_under(event.position, window, cx).and_then(|(hint, part)| Some((hint, part?)));
            part.filter(|(hint, part)| provider.is_some_and(|provider| provider.leads(self.inlay_hints.hints[*hint].id, *part, cx)))
        } else {
            self.hint_link(event.position, event.modifiers, window, cx)
        };
        let Some(((hint, part), provider)) = followed.zip(self.inlay_hints.provider.clone()) else { return false };
        let id = self.inlay_hints.hints[hint].id;
        self.inlay_hints.link = None;
        cx.notify();
        window.defer(cx, move |window, cx| provider.open(id, part, window, cx));
        true
    }

    /// The mouse moved: shows the tooltip of the hint under it. Whether there is one.
    pub(super) fn hover_hint(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let over = self.hint_under(event.position, window, cx).filter(|_| event.pressed_button.is_none());
        let known = std::mem::replace(&mut self.inlay_hints.hovered, over);
        let is_color = |hint: Option<(usize, _)>| hint.and_then(|(hint, _)| self.inlay_hints.hints.get(hint)?.color);
        if known != over && is_color(known).is_some() {
            self.hide_hint(cx);
        }
        let Some((hint, part)) = over else { return false };
        if known == over {
            return true;
        }
        self.close_hover(cx);
        let (id, offset) = (self.inlay_hints.hints[hint].id, self.inlay_hints.hints[hint].offset);
        if let Some(color) = self.inlay_hints.hints[hint].color {
            // `PresentationFactory.showTooltip`: at the mouse.
            let (bounds, _) = self.painted.get();
            let x = event.position.x - self.text_left(bounds, &self.gutter(cx), cx) + self.scroll.x;
            self.show_hint_at(EditorHint::new(color_text(color), HintPosition::Above), offset, Some(f32::from(x)), cx);
            return true;
        }
        let asked =
            self.inlay_hints.provider.clone().filter(|_| window.is_window_active()).and_then(|provider| provider.tooltip(id, part, cx));
        if let Some(asked) = asked {
            cx.spawn_in(window, async move |this, cx| {
                let Some(documentation) = asked.await else { return };
                this.update_in(cx, |this, window, cx| {
                    if this.inlay_hints.hovered == over {
                        this.show_documentation_at(offset, documentation, window, cx);
                    }
                })
                .ok();
            })
            .detach();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hint(offset: usize, parts: &[&str]) -> InlayHint {
        InlayHint {
            offset,
            parts: parts.iter().map(|part| part.to_string().into()).collect(),
            padding: (false, false),
            id: 0,
            color: None,
            key: None,
        }
    }

    fn after(start: usize, end: usize, inserted: usize, past: Option<usize>) -> Vec<usize> {
        let mut hints = [2, 5, 5, 9].map(|offset| hint(offset, &["a"])).to_vec();
        follow(&mut hints, start, end, inserted, past);
        hints.into_iter().map(|hint| hint.offset).collect()
    }

    #[test]
    fn hints_follow_the_text() {
        assert_eq!(after(0, 0, 3, None), [5, 8, 8, 12]);
        assert_eq!(after(6, 8, 0, None), [2, 5, 5, 7]);
        // What is typed goes where the caret is among the hints of its place, and else after them.
        assert_eq!(after(5, 5, 1, Some(0)), [2, 6, 6, 10]);
        assert_eq!(after(5, 5, 1, Some(1)), [2, 5, 6, 10]);
        assert_eq!(after(5, 5, 1, Some(2)), [2, 5, 5, 10]);
        assert_eq!(after(5, 5, 1, None), [2, 5, 5, 10]);
        // Those within deleted text go with it, not those at its ends.
        assert_eq!(after(4, 6, 0, None), [2, 7]);
        assert_eq!(after(5, 9, 0, None), [2, 5, 5, 5]);
        assert_eq!(after(2, 5, 1, None), [2, 3, 3, 7]);
    }

    #[test]
    fn colors_are_told_in_two_ways() {
        assert_eq!(color_text([0x33, 0x66, 0x99, 255]), "rgb(51 102 153)\n#336699");
        assert_eq!(color_text([255, 0, 0, 128]), "rgb(255 0 0 / 50%)\n#ff000080");
        assert_eq!(color_text([0, 0, 0, 0]), "rgb(0 0 0 / 0)\n#00000000");
    }

    #[test]
    fn long_hints_are_cut() {
        let shown =
            |parts: &[&str]| shown_parts(&hint(0, parts)).into_iter().map(|(text, part)| (text.to_string(), part)).collect::<Vec<_>>();
        assert_eq!(shown(&[": i32"]), [(": i32".to_owned(), Some(0))]);
        assert_eq!(shown(&[&"a".repeat(43)]), [("a".repeat(42) + "...", Some(0))]);
        assert_eq!(shown(&[": ", &"a".repeat(41), "b"]), [(": ".to_owned(), Some(0)), ("...".to_owned(), None)]);
    }
}
